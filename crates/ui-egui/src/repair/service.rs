use super::providers::Provider;
use super::*;
#[cfg(not(target_arch = "wasm32"))]
pub fn edit(
    src: &RgbaImage,
    mask: &[bool],
    band: i32,
    provider: Provider,
    endpoint: String,
    key: String,
    model: String,
    prompt: String,
) -> Result<RgbaImage, String> {
    let url = endpoint.trim();
    if !provider.valid_endpoint(url) {
        return Err("请检查接口地址".into());
    }
    if model.trim().is_empty()
        || !model.trim().bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b) || (provider != Provider::Gemini && b == b'/'))
    {
        return Err("请检查模型 ID".into());
    }
    let model = model.trim();
    let boundary = format!("Figme{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    let mut body = Vec::new();
    for (name, val) in [("model", model.trim()), ("prompt", prompt.trim()), ("n", "1"), ("size", "1024x1024")] {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{val}\r\n").as_bytes());
    }
    let dist = pixels::distance(mask, src.width() as usize, false);
    let mut matte = src.clone();
    for (p, d) in matte.pixels_mut().zip(&dist) {
        p.0 = [0, 0, 0, if *d <= 9 * band { 0 } else { 255 }];
    }
    // Pad with edge samples only. Do not send any extra pixels outside the preview.
    let (w, h) = src.dimensions();
    let side = w.max(h);
    let (left, top) = ((side - w) / 2, (side - h) / 2);
    let square = RgbaImage::from_fn(side, side, |x, y| src[(x.saturating_sub(left).min(w - 1), y.saturating_sub(top).min(h - 1))]);
    let mut square_mask = RgbaImage::from_pixel(side, side, Rgba([0, 0, 0, 255]));
    image::imageops::replace(&mut square_mask, &matte, left.into(), top.into());
    let agent: ureq::Agent = ureq::Agent::config_builder().max_redirects(0).timeout_global(Some(std::time::Duration::from_secs(180))).build().into();

    let mut req = agent.post(url);
    if !key.trim().is_empty() {
        req = if provider == Provider::Gemini {
            req.header("x-goog-api-key", key.trim())
        } else {
            req.header("Authorization", format!("Bearer {}", key.trim()))
        };
    }
    let result = if matches!(provider, Provider::OpenAI | Provider::Custom) {
        for (name, img) in [("image", &square), ("mask", &square_mask)] {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{name}.png\"\r\nContent-Type: image/png\r\n\r\n"
                )
                .as_bytes(),
            );
            body.extend(png(img)?);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

        req.header("Content-Type", format!("multipart/form-data; boundary={boundary}")).send(body.as_slice())
    } else {
        // Multi-reference editors receive an opaque black/white guide as image 2.
        for px in square_mask.pixels_mut() {
            let v = 255 - px[3];
            *px = Rgba([v, v, v, 255]);
        }
        let side = side.clamp(512, 2048);
        let encode = |img: &RgbaImage| -> Result<String, String> {
            let image = image::imageops::resize(img, side, side, image::imageops::FilterType::Triangle);
            Ok(STANDARD.encode(png(&image)?))
        };
        let image = encode(&square)?;
        let guide = encode(&square_mask)?;
        let task = format!(
            "图1是原图，图2是黑白选区指示图。只修改图1中对应白色的区域，黑色区域保持原样。仅返回编辑后的图1，保持正方形构图，不要绘制指示图。\n{prompt}"
        );
        let uri = |b: &str| format!("data:image/png;base64,{b}");
        use serde_json::json;
        let payload = match provider {
            Provider::Seedream | Provider::ArkPlan => {
                json!({"model":model,"image":[uri(&image),uri(&guide)],"prompt":task,"size":"2048x2048","response_format":"b64_json","stream":false})
            }
            Provider::Qwen => {
                json!({"model":model,"input":{"messages":[{"role":"user","content":[{"image":uri(&image)},{"image":uri(&guide)},{"text":task}]}]},"parameters":{"n":1}})
            }
            Provider::Gemini => {
                json!({"contents":[{"role":"user","parts":[{"inlineData":{"mimeType":"image/png","data":image}},{"inlineData":{"mimeType":"image/png","data":guide}},{"text":task}]}],"generationConfig":{"responseModalities":["TEXT","IMAGE"],"imageConfig":{"aspectRatio":"1:1"}}})
            }
            _ => unreachable!(),
        };
        req.send_json(payload)
    };
    let mut response = result.map_err(|e| match e {
        ureq::Error::StatusCode(n) => format!("图像服务返回 {n}，请检查模型、密钥或选区大小"),
        _ => "无法连接或请求超时，请检查接口".to_owned(),
    })?;
    let data: serde_json::Value = response.body_mut().with_config().limit(48 * 1024 * 1024).read_json().map_err(|_| "未收到有效的 JSON 返图")?;

    let parts = data.pointer("/candidates/0/content/parts").and_then(|v| v.as_array());
    let value = match provider {
        Provider::Gemini => parts.and_then(|p| p.iter().find_map(|v| v.pointer("/inlineData/data").or_else(|| v.pointer("/inline_data/data")))),
        Provider::Qwen => {
            data.pointer("/output/choices/0/message/content").and_then(|v| v.as_array()).and_then(|v| v.iter().find_map(|p| p.get("image")))
        }
        _ => data.pointer("/data/0/b64_json").or_else(|| data.pointer("/data/0/url")),
    }
    .and_then(|v| v.as_str())
    .ok_or("未收到图片，请检查模型权限或提示词")?;
    let bytes = if value.starts_with("https://") {
        // The returned URL is signed by the provider. Never forward credentials to storage.
        let mut resp = agent.get(value).call().map_err(|_| "返图下载失败")?;
        resp.body_mut().with_config().limit(36 * 1024 * 1024).read_to_vec().map_err(|_| "返图下载不完整")?
    } else {
        let encoded = if value.starts_with("data:image/") { value.split_once(";base64,").ok_or("返图格式错误")?.1 } else { value };
        STANDARD.decode(encoded).map_err(|_| "返图编码无效")?
    };
    let reader = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().map_err(|_| "无法识别返图")?;
    let (a, b) = reader.into_dimensions().map_err(|_| "返图格式无效")?;
    if a == 0 || b == 0 || a.max(b) > 8192 || a as u64 * b as u64 > 20000000 {
        return Err("返图尺寸超出范围".into());
    }
    let ratio = a as f64 / b as f64;
    if !(0.94..=1.06).contains(&ratio) {
        return Err("返图比例与原图不符，已停止贴回。请使用保持原比例的模型".into());
    }
    let raw = image::load_from_memory(&bytes).map_err(|_| "无法读取返图")?.into_rgba8();
    let x = left * a / side;
    let y = top * b / side;
    let cropped = image::imageops::crop_imm(&raw, x, y, (w * a / side).max(1), (h * b / side).max(1)).to_image();
    Ok(pixels::align(src, &cropped, &dist, band))
}
