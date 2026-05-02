pub mod ast;
pub mod lexer;
pub mod parser;
pub mod normalize;
pub mod typecheck;
pub mod codegen;

use std::collections::HashMap;
use thiserror::Error;

/// Reserved type_id for strings. High bit set so it can't collide with
/// user-defined node type_ids (which start at 1 and increase).
pub const STRING_TYPE_ID: u32 = 0x8000_0001;

#[derive(Debug, Error)]
pub enum CompileError {
    #[error("parse error: {0}")]
    Parse(String),
    #[error("type error: {0}")]
    Type(String),
    #[error("codegen error: {0}")]
    Codegen(String),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum LayoutKind {
    Node,
    List,
}

impl Default for LayoutKind {
    fn default() -> Self {
        LayoutKind::Node
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct NodeLayout {
    pub name: String,
    /// For nodes: the size of the field area, in bytes, after the 16-byte header.
    /// For lists: the per-element pointer size is 4 and there is a 4-byte length
    /// prefix at payload offset 0; total payload bytes = 4 + 4*length, computed
    /// at runtime from the length read from memory.
    pub payload_size: u32,
    /// For nodes: offsets within payload that are node/string pointers, used by
    /// the runtime to substitute child hashes during hashing. Unused for lists.
    pub node_ptr_offsets: Vec<u32>,
    #[serde(default)]
    pub kind: LayoutKind,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Layouts {
    pub by_type_id: HashMap<u32, NodeLayout>,
}

#[derive(Debug)]
pub struct Compiled {
    pub wasm: Vec<u8>,
    pub layouts: Layouts,
}

pub fn compile(source: &str) -> Result<Compiled, CompileError> {
    let tokens = lexer::lex(source).map_err(CompileError::Parse)?;
    let program = parser::parse(&tokens).map_err(CompileError::Parse)?;
    let program = normalize::normalize(program).map_err(CompileError::Parse)?;
    let typed = typecheck::check(program).map_err(CompileError::Type)?;
    let wasm = codegen::emit(&typed).map_err(CompileError::Codegen)?;

    let mut layouts = Layouts::default();
    for (_, info) in &typed.env.nodes {
        let mut node_ptr_offsets = Vec::new();
        for (i, (_, fty)) in info.fields.iter().enumerate() {
            // Anything that's a pointer to a hash-bearing blob (node OR string OR list)
            // participates in Merkle substitution.
            if matches!(
                fty,
                typecheck::Ty::Node(_) | typecheck::Ty::String | typecheck::Ty::List(_)
            ) {
                let payload_off = info.field_offsets[i] - typecheck::HEADER_SIZE;
                node_ptr_offsets.push(payload_off);
            }
        }
        layouts.by_type_id.insert(
            info.type_id,
            NodeLayout {
                name: info.name.clone(),
                payload_size: info.payload_size,
                node_ptr_offsets,
                kind: LayoutKind::Node,
            },
        );
    }
    for (_, linfo) in &typed.env.lists {
        layouts.by_type_id.insert(
            linfo.type_id,
            NodeLayout {
                name: linfo.name.clone(),
                payload_size: 0, // computed at runtime from the length prefix
                node_ptr_offsets: Vec::new(),
                kind: LayoutKind::List,
            },
        );
    }

    Ok(Compiled { wasm, layouts })
}
