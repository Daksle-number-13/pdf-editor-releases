// Windows 실행 파일에 앱 아이콘·제품 정보 넣기
fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app.ico");
        res.set("ProductName", "DAKSLE PDF 편집기");
        res.set("FileDescription", "DAKSLE PDF 편집기");
        res.set("CompanyName", "DAKSLE");
        res.set_language(0x0412);
        if let Err(e) = res.compile() {
            println!("cargo:warning=아이콘 리소스를 넣지 못했습니다(실행에는 영향 없음): {e}");
        }
    }
}
