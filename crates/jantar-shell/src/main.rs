//! jantar-shell entry point. Placeholder until stage 1 (see the project plan).

fn main() {
    println!("jantar-shell {}", env!("CARGO_PKG_VERSION"));
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert!(!env!("CARGO_PKG_VERSION").is_empty());
    }
}
