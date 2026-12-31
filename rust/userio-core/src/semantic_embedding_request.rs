//! Pure legacy instruction_query and single-query embedding body shape.
//! No caller authority, provider, vector, transport, credentials or effect.
//! The opaque shape has no Serialize, Debug, raw body getter or sender.
use crate::inbox_envelope_metadata::python_trim;

const QUERY_INSTRUCTION: &str =
    "Given a query, retrieve relevant messages from a conversation history.";
const QUERY_INSTRUCTION_MODEL_MARKER: &str = "qwen3-embedding";

/// Pure legacy endpoint suffix from a caller-supplied base string. Not a
/// getter of any retained endpoint or a request/transport permission.
pub fn legacy_embedding_endpoint(base: &str) -> String {
    let base = python_trim(base).trim_end_matches('/');
    if base.ends_with("/embeddings") {
        base.to_owned()
    } else if base.ends_with("/v1") {
        format!("{base}/embeddings")
    } else {
        format!("{base}/v1/embeddings")
    }
}

/// Exact legacy model-specific query formatting for ordinary typed strings.
/// The caller has already selected the model and query. Existing instruction
/// prefix is retained without duplication; documents are not touched.
pub fn instruction_query(model: &str, query: &str) -> String {
    if python_trim(query).is_empty()
        || !model
            .to_lowercase()
            .contains(QUERY_INSTRUCTION_MODEL_MARKER)
        || query.to_lowercase().starts_with("instruct:")
    {
        return query.to_owned();
    }
    format!("Instruct: {QUERY_INSTRUCTION}\nQuery: {query}")
}

/// Fixed ordinary legacy payload shape: model and exactly one input query.
/// This value is not a request, provider receipt, owner proof or grant.
/// No raw field/body getter, Debug, Serialize or transport operation.
#[derive(Eq, PartialEq)]
pub struct SemanticEmbeddingQueryShape {
    model: String,
    input: [String; 1],
}

/// Pure construction over selected typed values only. Actual retained source
/// must independently bind these values to its verified semantic query and
/// selected deployment model. Reject blank model/query in this query-only
/// subset rather than creating a fake batch or empty provider request.
pub fn single_query_embedding_shape(
    model: &str,
    query: &str,
) -> Option<SemanticEmbeddingQueryShape> {
    if python_trim(model).is_empty() || python_trim(query).is_empty() {
        return None;
    }
    Some(SemanticEmbeddingQueryShape {
        model: model.to_owned(),
        input: [instruction_query(model, query)],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_qwen_marker_case_prefix_and_preserved_query() {
        assert_eq!(instruction_query("QWEN3-Embedding-fixture","  Mixed Case  "),
            "Instruct: Given a query, retrieve relevant messages from a conversation history.\nQuery:   Mixed Case  ");
        assert_eq!(
            instruction_query(
                "fixture-Qwen3-Embedding",
                "INSTRUCT: existing\nQuery: fixture"
            ),
            "INSTRUCT: existing\nQuery: fixture"
        );
        assert_eq!(instruction_query("fixture-Qwen3-Embedding"," Instruct: leading"),"Instruct: Given a query, retrieve relevant messages from a conversation history.\nQuery:  Instruct: leading");
        assert_eq!(
            instruction_query("other-fixture", " Mixed Case "),
            " Mixed Case "
        );
        assert_eq!(
            instruction_query("Qwen3-Embedding", "\u{1c}\t "),
            "\u{1c}\t "
        );
    }
    #[test]
    fn opaque_fixed_model_and_single_input_no_empty_batch() {
        let shape = single_query_embedding_shape("fixture-model", "fictional text").unwrap();
        assert_eq!(shape.model, "fixture-model");
        assert_eq!(shape.input, ["fictional text"]);
        let instruct =
            single_query_embedding_shape("qwen3-embedding-fixture", "fictional text").unwrap();
        assert_eq!(
            instruct.input,
            [format!(
                "Instruct: {QUERY_INSTRUCTION}\nQuery: fictional text"
            )]
        );
        assert!(single_query_embedding_shape("", "fictional text").is_none());
        assert!(single_query_embedding_shape("fixture-model", " \t ").is_none());
        assert!(shape != instruct);
    }
}
