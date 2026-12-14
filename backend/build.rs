fn main() {
    #[cfg(windows)]
    {
        let icon_path = std::path::Path::new("../assets/icon.ico");
        println!("cargo:rerun-if-changed=../assets/icon.ico");
        if icon_path.is_file() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("../assets/icon.ico");
            res.set("ProductName", "Spicetify Uncensor");
            res.set("FileDescription", "Spicetify Uncensor Backend");
            res.set("OriginalFilename", "spicetify-uncensor.exe");
            res.set("InternalName", "spicetify-uncensor");
            res.compile().expect("failed to compile Windows resources");
        }
    }
}
