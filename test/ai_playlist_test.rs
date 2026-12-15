use super::*;

#[test]
fn extracts_json_from_fenced_response() {
    let value =
        extract_json("Here is the result:\n```json\n{\"queries\":[\"jazz\",\"bebop\"]}\n```")
            .unwrap();
    assert_eq!(value["queries"][0], "jazz");
}

#[test]
fn extracts_json_array_from_noisy_response() {
    let value = extract_json("IDs:\n[\"id1\", \"id2\"]\nDone.").unwrap();
    assert_eq!(value[0], "id1");
}

#[test]
fn ignores_unbalanced_leading_brace() {
    let value = extract_json("not json { {\"ids\":[\"id1\"]}").unwrap();
    assert_eq!(value["ids"][0], "id1");
}

#[test]
fn sanitizes_and_deduplicates_queries() {
    let tried = HashSet::from(["old query".to_string()]);
    let queries = sanitize_queries(
        vec![
            "new query".to_string(),
            " NEW QUERY ".to_string(),
            "old query".to_string(),
            String::new(),
        ],
        &tried,
    );
    assert_eq!(queries, vec!["new query"]);
}
