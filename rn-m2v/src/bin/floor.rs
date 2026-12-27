fn main() {
    let mut args = std::env::args().skip(1);
    // A staged floor probe must query the exact same loader/ICD as the side bundle.
    let sibling = std::env::current_exe().expect("probe path");
    let vk = sibling
        .parent()
        .unwrap()
        .join("RedNaviM2VDriver.bundle/Contents/Resources/vk");
    let loader = args
        .next()
        .unwrap_or_else(|| vk.join("libvulkan.1.dylib").to_string_lossy().into_owned());
    let icd = args.next().unwrap_or_else(|| {
        vk.join("libvulkan_radeon.dylib")
            .to_string_lossy()
            .into_owned()
    });
    if !std::path::Path::new(&loader).is_file() || !std::path::Path::new(&icd).is_file() {
        eprintln!("use the staged probe or specify rn_m2v_floor LOADER ICD");
        std::process::exit(2);
    }
    match rn_m2v::probe_floor(&loader, &icd) {
        Ok(report) => {
            print!("{report}");
        }
        Err(report) => {
            eprintln!("{report}");
            std::process::exit(1);
        }
    }
}
