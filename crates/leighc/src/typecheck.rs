use crate::ast::*;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    Integer,
    Float,
    Bool,
    String,
    Node(String),
    List(Box<Ty>),
    Unit,
}

pub const HEADER_SIZE: u32 = 16; // hash:8 + parent:4 + type_id:4
pub const HEADER_HASH_OFFSET: u32 = 0;
pub const HEADER_PARENT_OFFSET: u32 = 8;
pub const HEADER_TYPE_ID_OFFSET: u32 = 12;

#[derive(Debug, Clone)]
pub struct NodeInfo {
    pub name: String,
    pub type_id: u32,
    pub fields: Vec<(String, Ty)>,
    pub field_offsets: Vec<u32>, // parallel to fields; offset from node base (incl. header)
    pub payload_size: u32,       // size of all fields, no header
}

pub fn ty_size_bytes(t: &Ty) -> u32 {
    match t {
        Ty::Integer => 8,
        Ty::Float => 8,
        Ty::Bool => 4,
        Ty::String => 4,    // ptr — strings still TODO
        Ty::Node(_) => 4,   // ptr to nested node
        Ty::List(_) => 4,   // ptr — lists still TODO
        Ty::Unit => 0,
    }
}

#[derive(Debug, Clone)]
pub struct FnInfo {
    pub name: String,
    pub params: Vec<(String, Ty)>, // synthesized positional name -> type
    pub return_ty: Ty,
}

#[derive(Debug, Clone)]
pub struct ListInfo {
    pub name: String,
    pub type_id: u32,
    /// Element type. Always a node type (primitives are auto-wrapped during register_list).
    pub element_node: String,
}

#[derive(Debug, Default)]
pub struct TypeEnv {
    pub nodes: HashMap<String, NodeInfo>,
    pub lists: HashMap<String, ListInfo>,
    pub fns: HashMap<String, FnInfo>,
    pub instances: HashMap<String, Ty>,
    /// Counter shared by nodes and lists for type_id assignment. Strings live at
    /// 0x80000001 (high bit), so they don't collide with this 1-based counter.
    pub next_type_id: u32,
}

#[derive(Debug)]
pub struct TypedProgram {
    pub env: TypeEnv,
    pub program: Program,
}

pub fn check(program: Program) -> Result<TypedProgram, String> {
    let mut env = TypeEnv::default();
    // `print` is a polymorphic builtin — handled directly in infer_expr / codegen,
    // not registered as a regular fn.

    // Pre-register built-in primitive wrapper node types. These are real,
    // user-visible single-field nodes (named `Integer`, `Float`, `Bool`, `String`)
    // with stable type_ids assigned before any user types.
    register_primitive_wrapper(&mut env, &Primitive::Integer);
    register_primitive_wrapper(&mut env, &Primitive::Float);
    register_primitive_wrapper(&mut env, &Primitive::Bool);
    register_primitive_wrapper(&mut env, &Primitive::String);

    // pass 1: collect type-level decls (nodes, lists, fns) so order doesn't matter
    for decl in &program.decls {
        match decl {
            Decl::Node(n) => register_node(&mut env, n)?,
            Decl::List(l) => register_list(&mut env, l)?,
            _ => {}
        }
    }
    for decl in &program.decls {
        if let Decl::Fn(f) = decl {
            register_fn_signature(&mut env, f)?;
        }
    }

    // pass 2: check function bodies and instance values
    for decl in &program.decls {
        match decl {
            Decl::Fn(f) => check_fn_body(&env, f)?,
            Decl::Instance(inst) => {
                let _t = infer_expr(&env, &HashMap::new(), &inst.value)?;
                // For v0 we don't enforce a declared type here — top-level instances
                // take whatever shape they're constructed with.
            }
            _ => {}
        }
    }

    Ok(TypedProgram { env, program })
}

/// Resolve a TypeRef. Primitive names produce the inline primitive `Ty`. The
/// wrapper node type with the same name (e.g. `Integer`) exists separately
/// and is reachable via `TypeRef::Named("Integer")` — that's how users build a
/// real wrapper node when they need one (e.g. as a list element).
///
/// In other words: `Integer` in *type-annotation position* means inline; the
/// wrapping happens only at construction sites that need a node pointer.
fn resolve_type(env: &TypeEnv, t: &TypeRef) -> Result<Ty, String> {
    match t {
        TypeRef::Primitive(p) => Ok(ty_for_primitive(p)),
        TypeRef::Named(n) => {
            if env.nodes.contains_key(n) {
                Ok(Ty::Node(n.clone()))
            } else if let Some(linfo) = env.lists.get(n) {
                Ok(Ty::List(Box::new(Ty::Node(linfo.element_node.clone()))))
            } else {
                Err(format!("unknown type `{n}`"))
            }
        }
        TypeRef::AnonNode(_) => {
            Err("anonymous node types are not yet implemented in v0".into())
        }
    }
}

pub fn primitive_wrapper_name(p: &Primitive) -> &'static str {
    match p {
        Primitive::Integer => "Integer",
        Primitive::Float => "Float",
        Primitive::Bool => "Bool",
        Primitive::String => "String",
    }
}

fn ty_for_primitive(p: &Primitive) -> Ty {
    match p {
        Primitive::Integer => Ty::Integer,
        Primitive::Float => Ty::Float,
        Primitive::Bool => Ty::Bool,
        Primitive::String => Ty::String,
    }
}

fn next_type_id(env: &mut TypeEnv) -> u32 {
    env.next_type_id += 1;
    env.next_type_id
}

fn register_node(env: &mut TypeEnv, n: &NodeDecl) -> Result<(), String> {
    if env.nodes.contains_key(&n.name) {
        return Err(format!("duplicate node type `{}`", n.name));
    }
    let type_id = next_type_id(env);
    let mut fields = Vec::new();
    let mut field_offsets = Vec::new();
    let mut cursor: u32 = HEADER_SIZE;
    for f in &n.fields {
        let ty = match &f.ty {
            TypeRef::Primitive(p) => match p {
                Primitive::Integer => Ty::Integer,
                Primitive::Float => Ty::Float,
                Primitive::Bool => Ty::Bool,
                Primitive::String => Ty::String,
            },
            TypeRef::Named(name) => Ty::Node(name.clone()), // resolved later by lookup
            TypeRef::AnonNode(_) => {
                return Err("anonymous node fields not yet implemented in v0".into())
            }
        };
        let size = ty_size_bytes(&ty);
        // align 8-byte values to 8 from node base
        if size == 8 && cursor % 8 != 0 {
            cursor += 8 - (cursor % 8);
        }
        field_offsets.push(cursor);
        cursor += size;
        fields.push((f.name.clone(), ty));
    }
    let payload_size = cursor - HEADER_SIZE;
    env.nodes.insert(
        n.name.clone(),
        NodeInfo {
            name: n.name.clone(),
            type_id,
            fields,
            field_offsets,
            payload_size,
        },
    );
    Ok(())
}

fn register_list(env: &mut TypeEnv, l: &ListDecl) -> Result<(), String> {
    if env.lists.contains_key(&l.name) {
        return Err(format!("duplicate list type `{}`", l.name));
    }
    // Per the spec, `list X<T>` for a primitive T is shorthand for
    // `list X<node { value: T }>`. Auto-wrap by synthesizing a shared
    // node type per primitive (e.g. `__LeighWrapInteger`) and pointing the
    // list element at it.
    let element_node = match &l.element {
        TypeRef::Primitive(p) => primitive_wrapper_name(p).to_string(),
        TypeRef::Named(n) => {
            if !env.nodes.contains_key(n) {
                return Err(format!(
                    "list `{}` element references unknown type `{n}`",
                    l.name
                ));
            }
            n.clone()
        }
        TypeRef::AnonNode(_) => {
            return Err("anonymous-node list elements not yet supported".into())
        }
    };
    let type_id = next_type_id(env);
    env.lists.insert(
        l.name.clone(),
        ListInfo {
            name: l.name.clone(),
            type_id,
            element_node,
        },
    );
    Ok(())
}

/// Register a built-in single-value wrapper node for a primitive type.
/// Called at env init so the wrapper types exist before any user code is
/// processed. Idempotent.
fn register_primitive_wrapper(env: &mut TypeEnv, p: &Primitive) {
    let name = primitive_wrapper_name(p);
    if env.nodes.contains_key(name) {
        return;
    }
    let prim_ty = ty_for_primitive(p);
    let type_id = next_type_id(env);
    let size = ty_size_bytes(&prim_ty);
    let mut cursor: u32 = HEADER_SIZE;
    if size == 8 && cursor % 8 != 0 {
        cursor += 8 - (cursor % 8);
    }
    let field_offset = cursor;
    let payload_size = size;
    env.nodes.insert(
        name.into(),
        NodeInfo {
            name: name.into(),
            type_id,
            fields: vec![("value".into(), prim_ty)],
            field_offsets: vec![field_offset],
            payload_size,
        },
    );
}

fn register_fn_signature(env: &mut TypeEnv, f: &FnDecl) -> Result<(), String> {
    let mut params = Vec::new();
    for p in &f.params {
        let pty = resolve_type(env, &p.ty)?;
        // For destructure: each named field becomes a positional name with the type
        // of that field on the param's struct. For v0 (single-value nodes) we treat
        // a destructured `value` as the underlying primitive.
        if p.fields.is_empty() {
            // shorthand: a destructure of a single-value node defaults to "value"
            let field_ty = resolve_field(env, &pty, "value")?;
            params.push(("value".into(), field_ty));
            continue;
        }
        for fname in &p.fields {
            let field_ty = resolve_field(env, &pty, fname)?;
            params.push((fname.clone(), field_ty));
        }
    }
    let return_ty = match &f.return_ty {
        Some(t) => resolve_type(env, t)?,
        None => Ty::Unit,
    };
    env.fns.insert(
        f.name.clone(),
        FnInfo {
            name: f.name.clone(),
            params,
            return_ty,
        },
    );
    Ok(())
}

fn resolve_field(env: &TypeEnv, ty: &Ty, fname: &str) -> Result<Ty, String> {
    // `.hash` is available on anything with a stored hash header.
    if fname == "hash" {
        match ty {
            Ty::Node(_) | Ty::String | Ty::List(_) => return Ok(Ty::Integer),
            _ => {}
        }
    }
    // `.length` on lists is integer.
    if fname == "length" {
        if matches!(ty, Ty::List(_)) {
            return Ok(Ty::Integer);
        }
    }
    match ty {
        Ty::Node(n) => {
            let info = env
                .nodes
                .get(n)
                .ok_or_else(|| format!("unknown node `{n}`"))?;
            info.fields
                .iter()
                .find(|(k, _)| k == fname)
                .map(|(_, t)| t.clone())
                .ok_or_else(|| format!("node `{n}` has no field `{fname}`"))
        }
        other => Err(format!("cannot access field `{fname}` on {other:?}")),
    }
}

fn check_fn_body(env: &TypeEnv, f: &FnDecl) -> Result<(), String> {
    let info = env
        .fns
        .get(&f.name)
        .ok_or_else(|| format!("internal: missing fn signature {}", f.name))?;
    let mut locals: HashMap<String, Ty> = info.params.iter().cloned().collect();
    for stmt in &f.body {
        check_stmt(env, &mut locals, stmt, &info.return_ty)?;
    }
    Ok(())
}

fn check_stmt(
    env: &TypeEnv,
    locals: &mut HashMap<String, Ty>,
    s: &Stmt,
    expected_ret: &Ty,
) -> Result<(), String> {
    match s {
        Stmt::Expr(e) => {
            infer_expr(env, locals, e)?;
            Ok(())
        }
        Stmt::Instance(inst) => {
            let t = infer_expr(env, locals, &inst.value)?;
            locals.insert(inst.name.clone(), t);
            Ok(())
        }
        Stmt::Return(e) => {
            let t = infer_expr(env, locals, e)?;
            if t != *expected_ret && *expected_ret != Ty::Unit {
                return Err(format!(
                    "return type mismatch: expected {:?}, got {:?}",
                    expected_ret, t
                ));
            }
            Ok(())
        }
        Stmt::Assign(a) => {
            // root must be a known local of node type
            let mut cur = locals
                .get(&a.root)
                .cloned()
                .ok_or_else(|| format!("unknown local `{}`", a.root))?;
            if a.path.is_empty() {
                return Err(format!("can't assign to bare local `{}` — fields only", a.root));
            }
            for (i, f) in a.path.iter().enumerate() {
                let is_last = i == a.path.len() - 1;
                if f == "hash" {
                    return Err("cannot assign to `.hash` (auto-computed)".into());
                }
                let ft = resolve_field(env, &cur, f)?;
                if is_last {
                    let vt = infer_expr(env, locals, &a.value)?;
                    if vt != ft {
                        return Err(format!(
                            "assign: field `{f}` is {:?}, value is {:?}",
                            ft, vt
                        ));
                    }
                } else {
                    cur = ft;
                }
            }
            Ok(())
        }
    }
}

fn infer_expr(env: &TypeEnv, locals: &HashMap<String, Ty>, e: &Expr) -> Result<Ty, String> {
    match e {
        Expr::IntLit(_) => Ok(Ty::Integer),
        Expr::FloatLit(_) => Ok(Ty::Float),
        Expr::BoolLit(_) => Ok(Ty::Bool),
        Expr::StringLit(_) => Ok(Ty::String),
        Expr::Ident(n) => locals
            .get(n)
            .cloned()
            .or_else(|| env.instances.get(n).cloned())
            .ok_or_else(|| format!("unknown identifier `{n}`")),
        Expr::Field(base, name) => {
            let bt = infer_expr(env, locals, base)?;
            resolve_field(env, &bt, name)
        }
        Expr::Call(name, args) => {
            if name == "print" {
                if args.len() != 1 {
                    return Err(format!("print expects 1 arg, got {}", args.len()));
                }
                let at = infer_expr(env, locals, &args[0])?;
                match at {
                    Ty::Integer
                    | Ty::String
                    | Ty::Bool
                    | Ty::Float
                    | Ty::Node(_)
                    | Ty::List(_) => {}
                    _ => return Err(format!("can't print {at:?}")),
                }
                return Ok(Ty::Unit);
            }
            let info = env
                .fns
                .get(name)
                .ok_or_else(|| format!("unknown function `{name}`"))?
                .clone();
            if args.len() != info.params.len() {
                return Err(format!(
                    "function `{name}` expects {} args, got {}",
                    info.params.len(),
                    args.len()
                ));
            }
            for (i, a) in args.iter().enumerate() {
                let at = infer_expr(env, locals, a)?;
                let pt = &info.params[i].1;
                if at != *pt {
                    return Err(format!(
                        "arg {i} of `{name}`: expected {:?}, got {:?}",
                        pt, at
                    ));
                }
            }
            Ok(info.return_ty)
        }
        Expr::Binary(op, l, r) => {
            let lt = infer_expr(env, locals, l)?;
            let rt = infer_expr(env, locals, r)?;
            match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
                    if lt == rt && (lt == Ty::Integer || lt == Ty::Float) {
                        Ok(lt)
                    } else {
                        Err(format!("arithmetic on incompatible types {:?} / {:?}", lt, rt))
                    }
                }
                BinOp::Eq | BinOp::Neq | BinOp::Lt | BinOp::Lte | BinOp::Gt | BinOp::Gte => {
                    if lt == rt {
                        Ok(Ty::Bool)
                    } else {
                        Err(format!("comparison on incompatible types {:?} / {:?}", lt, rt))
                    }
                }
            }
        }
        Expr::If {
            cond,
            then_branch,
            else_branch,
        } => {
            let ct = infer_expr(env, locals, cond)?;
            if ct != Ty::Bool {
                return Err(format!("if condition must be bool, got {:?}", ct));
            }
            let tt = infer_block(env, locals, then_branch)?;
            if let Some(eb) = else_branch {
                let et = infer_block(env, locals, eb)?;
                if tt != et {
                    return Err(format!(
                        "if branches differ: {:?} vs {:?}",
                        tt, et
                    ));
                }
            }
            Ok(tt)
        }
        Expr::NodeLiteral { type_name, fields } => match type_name {
            Some(n) => {
                let info = env
                    .nodes
                    .get(n)
                    .ok_or_else(|| format!("unknown node type `{n}`"))?;
                if fields.len() != info.fields.len() {
                    return Err(format!(
                        "node `{n}` expects {} fields, got {}",
                        info.fields.len(),
                        fields.len()
                    ));
                }
                for (fname, fexpr) in fields {
                    let expected = info
                        .fields
                        .iter()
                        .find(|(k, _)| k == fname)
                        .map(|(_, t)| t.clone())
                        .ok_or_else(|| format!("node `{n}` has no field `{fname}`"))?;
                    let actual = infer_expr(env, locals, fexpr)?;
                    if actual != expected {
                        return Err(format!(
                            "field `{fname}` of `{n}`: expected {:?}, got {:?}",
                            expected, actual
                        ));
                    }
                }
                Ok(Ty::Node(n.clone()))
            }
            None => Err("anonymous node literals not yet implemented in v0".into()),
        },
        Expr::ListLiteral {
            type_name,
            elements,
        } => match type_name {
            Some(n) => {
                let linfo = env
                    .lists
                    .get(n)
                    .cloned()
                    .ok_or_else(|| format!("unknown list type `{n}`"))?;
                let elem_node = linfo.element_node.clone();
                let wrapper_inner_ty = primitive_inside_wrapper(&elem_node);
                for el in elements {
                    let et = infer_expr(env, locals, el)?;
                    let ok = match (&wrapper_inner_ty, &et) {
                        // Element type is a primitive-wrapper; raw primitives lift in.
                        (Some(prim), val) if val == prim => true,
                        // Or the user passes a fully-constructed wrapper node.
                        (Some(_), Ty::Node(name)) if name == &elem_node => true,
                        // Element type is a real (non-wrapper) node; values must match exactly.
                        (None, Ty::Node(name)) if name == &elem_node => true,
                        _ => false,
                    };
                    if !ok {
                        return Err(format!(
                            "list `{n}` element: expected element compatible with {:?}, got {:?}",
                            elem_node, et
                        ));
                    }
                }
                Ok(Ty::List(Box::new(Ty::Node(elem_node))))
            }
            None => Err("untyped list literals not supported in v0".into()),
        },
        Expr::Index(base, idx) => {
            let bt = infer_expr(env, locals, base)?;
            let it = infer_expr(env, locals, idx)?;
            if it != Ty::Integer {
                return Err(format!("index must be integer, got {it:?}"));
            }
            match bt {
                Ty::List(elem) => Ok(*elem),
                other => Err(format!("can't index {other:?}")),
            }
        }
        Expr::ShorthandValue(_) => {
            Err("shorthand-value not lowered before typecheck".into())
        }
    }
}

/// If the given node-name is one of the built-in primitive wrappers, return
/// the underlying primitive type; otherwise None.
pub fn primitive_inside_wrapper(node_name: &str) -> Option<Ty> {
    match node_name {
        "Integer" => Some(Ty::Integer),
        "Float" => Some(Ty::Float),
        "Bool" => Some(Ty::Bool),
        "String" => Some(Ty::String),
        _ => None,
    }
}

// For v0 a List-of-T accepts T directly via the "every node is a length-1 list"
// rule, but we keep this tight: only exact-match for now. Iteration semantics
// will live in codegen, not assignability.
fn ty_assignable_to(a: &Ty, b: &Ty) -> bool {
    a == b
}

fn infer_block(
    env: &TypeEnv,
    outer: &HashMap<String, Ty>,
    block: &[Stmt],
) -> Result<Ty, String> {
    let mut locals = outer.clone();
    let mut last = Ty::Unit;
    for s in block {
        match s {
            Stmt::Expr(e) => {
                last = infer_expr(env, &locals, e)?;
            }
            Stmt::Instance(inst) => {
                let t = infer_expr(env, &locals, &inst.value)?;
                locals.insert(inst.name.clone(), t);
                last = Ty::Unit;
            }
            Stmt::Return(e) => {
                last = infer_expr(env, &locals, e)?;
            }
            Stmt::Assign(_) => {
                last = Ty::Unit;
            }
        }
    }
    Ok(last)
}
