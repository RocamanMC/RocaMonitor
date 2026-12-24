fn main() {
    println!("cargo:rerun-if-changed=assets/roca-monitor.ico");

    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/roca-monitor.ico");
        res.set("ProductName", "RocaMonitor");
        res.set("FileDescription", "Monitor ligero de sistema en la bandeja de Windows");
        res.set("CompanyName", "Rocaman");
        res.compile().expect("No se pudo compilar el recurso de Windows");
    }
}
