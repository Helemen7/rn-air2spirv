use metal2vulkan::Budget;
use metal2vulkan_runtime::Library;

fn dump(path: &str, names: &[&str]) {
    let bytes = std::fs::read(path).expect(path);
    let library = Library::parse(&bytes).expect("parse");
    for name in names {
        let Ok(function) = library.function(name) else {
            println!("{name}: missing");
            continue;
        };
        let properties = function.properties(&Budget::standard()).expect("properties");
        print!("{name}:");
        if let Some(attrs) = properties.vertex_attributes() {
            for attr in attrs {
                print!(
                    " [{} {} {:?} active={}]",
                    attr.attribute_index(),
                    attr.name(),
                    attr.attribute_type(),
                    attr.is_active()
                );
            }
        } else {
            print!(" no vertex attributes");
        }
        println!();
        match function.reflection(&Budget::standard()) {
            Ok(Some(reflection)) => {
                for arg in reflection.bindings() {
                    if let Some(buf) = arg.buffer() {
                        println!(
                            "  arg {} index={} type={:?} access={:?} size={} align={} data={:?}",
                            arg.name(),
                            arg.index(),
                            arg.binding_type(),
                            arg.access(),
                            buf.buffer_data_size(),
                            buf.buffer_alignment(),
                            buf.buffer_data_type()
                        );
                    } else {
                        println!(
                            "  arg {} index={} type={:?} access={:?}",
                            arg.name(),
                            arg.index(),
                            arg.binding_type(),
                            arg.access()
                        );
                    }
                }
            }
            Ok(None) => println!("  reflection: none"),
            Err(e) => println!("  reflection: {e}"),
        }
        match function.function_constants_dictionary() {
            Ok(constants) => {
                for (name, constant) in constants {
                    println!(
                        "  constant {name} index={:?} type={:?}",
                        constant.index(),
                        constant.data_type()
                    );
                }
            }
            Err(e) => println!("  constants: {e}"),
        }
    }
}

fn main() {
    dump(
        "/System/Library/Frameworks/CoreDisplay.framework/Versions/A/Resources/default.metallib",
        &["ViewportToNDC", "GPUPass", "ColorFill", "TextureCopy"],
    );
    dump(
        "/System/Library/Frameworks/QuartzCore.framework/Resources/default.metallib",
        &[
            "fixed_vert_lph_spc",
            "fixed_frag_lph_cph",
            "UberCompositeVertex",
            "SimpleVertex",
            "SimpleColorVertex",
        ],
    );
}
