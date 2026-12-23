fn main(){
 println!("cargo:rerun-if-changed=src/handles.m");
 if std::env::var("CARGO_CFG_TARGET_OS").as_deref()==Ok("macos"){
 cc::Build::new().file("src/handles.m").flag("-fobjc-arc").compile("figme_handles");
 println!("cargo:rustc-link-lib=framework=AppKit");
 }
}
