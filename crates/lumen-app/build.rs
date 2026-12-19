fn main() {
    // the .exe's icon and file details on Windows
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/lumen.ico");
        res.set("ProductName", "Lumen");
        res.set("FileDescription", "Lumen image editor");
        res.set("CompanyName", "TRYPWiRE");
        let _ = res.compile();
    }
}
