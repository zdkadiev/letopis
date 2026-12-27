//! Structural rules for the application layer from AGENTS.md.
use std::{fs, path::Path};
use syn::{Item, ItemStruct, Visibility};

#[test]
fn application_services_keep_dependencies_private_and_contracts_in_mod_rs() {
    // Given: the service modules in the current checkout.
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/service");
    for module in fs::read_dir(directory).unwrap() {
        let path = module.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if !name.ends_with(".rs") || name.ends_with("_test.rs") || name == "test_utils.rs" {
            continue;
        }

        // When: the top-level declarations are parsed without expanding test modules.
        let source = fs::read_to_string(&path).unwrap();
        let module = syn::parse_file(&source).unwrap();

        // Then: each implementation has one service and all traits belong to mod.rs.
        verify_declarations(name, &module.items);
    }
}

fn verify_declarations(module: &str, declarations: &[Item]) {
    let mut services = Vec::new();
    for declaration in declarations {
        match declaration {
            Item::Trait(contract) => {
                let name = &contract.ident;
                assert_eq!(
                    module, "mod.rs",
                    "move {name} from {module} to service/mod.rs"
                );
                assert!(
                    !name.to_string().ends_with("Read"),
                    "use the Reader suffix for {name}"
                );
            }
            Item::Struct(service) if service.ident.to_string().ends_with("Service") => {
                verify_private_fields(service);
                services.push(service.ident.to_string());
            }
            _ => {}
        }
    }
    let is_contract_or_utility = matches!(module, "mod.rs" | "types.rs" | "error.rs" | "utils.rs");
    assert_eq!(
        services.len(),
        usize::from(!is_contract_or_utility),
        "{module}: {services:?}"
    );
}

fn verify_private_fields(service: &ItemStruct) {
    for (index, field) in service.fields.iter().enumerate() {
        if !matches!(field.vis, Visibility::Inherited) {
            let name = field
                .ident
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| index.to_string());
            panic!("{}.{name} must be private", service.ident);
        }
    }
}
