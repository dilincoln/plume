//! Reads a `.tsx` source file into its syntax tree, as ESTree JSON (the shape every JavaScript
//! tool agrees on), so the rest of the registry reader does not depend on one parser's own types.

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;
use serde_json::Value;

/// The module's syntax tree (`{ "type": "Program", "body": [...] }`).
pub fn parse(source: &str) -> Result<Value, String> {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, source, SourceType::tsx()).parse();
    if ret.fatal_error {
        return Err("could not read the component's source: it is not valid TSX".into());
    }
    serde_json::from_str(&ret.program.to_estree_json(true, false)).map_err(|e| format!("could not read the component's syntax tree: {e}"))
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore]
    fn probe() {
        let src = std::fs::read_to_string(std::env::var("PROBE").unwrap()).unwrap();
        println!("{}", serde_json::to_string_pretty(&super::parse(&src).unwrap()).unwrap());
    }
}
