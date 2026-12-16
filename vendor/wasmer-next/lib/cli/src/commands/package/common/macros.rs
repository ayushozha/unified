macro_rules! bin_name {
    () => {
        match std::env::args().nth(0) {
            Some(n) => n,
            None => String::from("wasmer"),
        }
    };
}

pub(crate) use bin_name;
