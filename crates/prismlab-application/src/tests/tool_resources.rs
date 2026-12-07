use super::*;
use serde_json::json;

#[test]
fn pinned_resource_references_use_the_existing_decimal_string_wire_contract() {
    let wire = json!({"resource_id":"docs","version":"1","kind":"mcp"});
    let reference: ToolResourceRef = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&reference).unwrap(), wire);
    let mut unexpected = wire;
    unexpected["definition"] = json!({"secret":"not allowed here"});
    assert!(serde_json::from_value::<ToolResourceRef>(unexpected).is_err());
}
