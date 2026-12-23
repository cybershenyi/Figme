#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    OpenAI,
    Seedream,
    ArkPlan,
    Qwen,
    Gemini,
    Custom,
}
use Provider::*;
pub const ALL: [Provider; 6] = [OpenAI, Seedream, ArkPlan, Qwen, Gemini, Custom];
impl Provider {
    pub fn id(self) -> &'static str {
        match self {
            OpenAI => "openai",
            Seedream => "seedream",
            ArkPlan => "ark-plan",
            Qwen => "qwen",
            Gemini => "gemini",
            Custom => "custom",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            OpenAI => "OpenAI",
            Seedream => "豆包 · 按量 API",
            ArkPlan => "豆包 · 火山 Plan",
            Qwen => "千问 · 图像编辑",
            Gemini => "Google · Gemini",
            Custom => "自定义 · OpenAI 兼容",
        }
    }
    pub fn models(self) -> &'static [&'static str] {
        match self {
            OpenAI => {
                &["gpt-image-2.6-sunburst", "gpt-image-2.6-flare", "gpt-image-2.5-sunburst", "gpt-image-2.5-flare", "gpt-image-2", "gpt-image-1"]
            }
            ArkPlan => &["doubao-seedream-5.5", "doubao-seedream-5.0-pro", "doubao-seedream-5.0-flash"],
            Seedream => &["doubao-seedream-5-5-261028", "doubao-seedream-4-5-251128"],
            Qwen => &["qwen-image-edit-plus", "qwen-image-edit-plus-2025-10-30"],
            Gemini => &["gemini-3.1-flash-image", "gemini-3-pro-image", "gemini-2.5-flash-image"],
            Custom => &["gpt-image-2.6-sunburst", "gpt-image-2.5-sunburst", "gpt-image-1"],
        }
    }
    pub fn ark_base(self) -> Option<&'static str> {
        match self {
            Seedream => Some("https://ark.cn-beijing.volces.com/api/v3"),
            ArkPlan => Some("https://ark.cn-beijing.volces.com/api/plan/v3"),
            _ => None,
        }
    }
    pub fn valid_endpoint(self, url: &str) -> bool {
        if !valid_url(url) {
            return false;
        }
        if self.ark_base().is_some()
            && let Some((host, path)) = url.strip_prefix("https://").and_then(|v| v.split_once('/'))
            && host.trim_end_matches(":443").trim_end_matches('.').eq_ignore_ascii_case("ark.cn-beijing.volces.com")
        {
            return match self {
                ArkPlan => path == "api/plan/v3/images/generations",
                _ => path == "api/v3/images/generations",
            };
        }
        true
    }
    pub fn url(self, model: &str, custom: &str) -> String {
        match self {
            OpenAI => "https://api.openai.com/v1/images/edits".into(),
            Seedream | ArkPlan => {
                let base = custom.trim().trim_end_matches('/');
                if base.is_empty() {
                    return String::new();
                }
                if base.ends_with("/v3") || !base.split_once("://").is_some_and(|(_, rest)| rest.contains('/')) {
                    format!("{base}/images/generations")
                } else {
                    base.into()
                }
            }
            Qwen => "https://dashscope.aliyuncs.com/api/v1/services/aigc/multimodal-generation/generation".into(),
            Gemini => format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"),
            Custom => custom.trim().into(),
        }
    }
}
pub fn valid_url(url: &str) -> bool {
    let local = ["http://127.0.0.1:", "http://localhost:"]
        .iter()
        .any(|s| url.strip_prefix(s).and_then(|v| v.split_once('/')).is_some_and(|(port, _)| port.parse::<u16>().is_ok()));
    (url.strip_prefix("https://").is_some_and(|v| v.split_once('/').is_some_and(|(h, p)| !h.is_empty() && !p.is_empty())) || local)
        && !url.contains(['@', '?', '#', '\\'])
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ark_paths() {
        for p in [Seedream, ArkPlan] {
            let base = p.ark_base().unwrap();
            let full = format!("{base}/images/generations");
            assert_eq!(p.url("", base), full);
            assert_eq!(p.url("", &format!("{full}/")), full);
            assert!(p.valid_endpoint(&full));
            let other = if p == ArkPlan { Seedream } else { ArkPlan };
            assert!(!other.valid_endpoint(&full));
            assert_eq!(p.url("", "https://example.org/proxy/edit"), "https://example.org/proxy/edit");
        }
    }
}
