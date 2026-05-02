use crate::ast::*;
use crate::typecheck::{
    ty_size_bytes, NodeInfo, Ty, TypedProgram, HEADER_HASH_OFFSET, HEADER_PARENT_OFFSET,
    HEADER_SIZE, HEADER_TYPE_ID_OFFSET,
};
use crate::STRING_TYPE_ID;
use std::collections::HashMap;
use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, DataSection, EntityType, ExportKind, ExportSection,
    Function, FunctionSection, GlobalSection, GlobalType, ImportSection, Instruction, MemArg,
    MemoryType, Module, TypeSection, ValType,
};

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = FNV_OFFSET;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

/// Produce the bytes of a string blob for placement at a given memory offset.
/// Layout: [hash:i64 LE][parent:i32=0][type_id:i32=STRING_TYPE_ID][length:i32][bytes...].
/// Hash input matches the runtime: type_id_le_bytes || (length_le_bytes || bytes).
fn build_string_blob(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + 4 + s.len());
    let mut hash_input = Vec::with_capacity(4 + 4 + s.len());
    hash_input.extend_from_slice(&STRING_TYPE_ID.to_le_bytes());
    hash_input.extend_from_slice(&(s.len() as u32).to_le_bytes());
    hash_input.extend_from_slice(s.as_bytes());
    let h = fnv1a_64(&hash_input);

    out.extend_from_slice(&h.to_le_bytes()); // hash
    out.extend_from_slice(&0u32.to_le_bytes()); // parent
    out.extend_from_slice(&STRING_TYPE_ID.to_le_bytes()); // type_id
    out.extend_from_slice(&(s.len() as u32).to_le_bytes()); // length
    out.extend_from_slice(s.as_bytes());
    out
}

fn align_up(x: u32, align: u32) -> u32 {
    (x + align - 1) & !(align - 1)
}

/// Walk the program AST and collect every distinct string literal.
fn collect_string_literals(prog: &Program) -> Vec<String> {
    let mut seen: std::collections::HashSet<String> = Default::default();
    let mut out = Vec::new();
    fn visit_expr(
        e: &Expr,
        out: &mut Vec<String>,
        seen: &mut std::collections::HashSet<String>,
    ) {
        match e {
            Expr::StringLit(s) => {
                if seen.insert(s.clone()) {
                    out.push(s.clone());
                }
            }
            Expr::Field(b, _) => visit_expr(b, out, seen),
            Expr::Call(_, args) => {
                for a in args {
                    visit_expr(a, out, seen);
                }
            }
            Expr::Binary(_, l, r) => {
                visit_expr(l, out, seen);
                visit_expr(r, out, seen);
            }
            Expr::If {
                cond,
                then_branch,
                else_branch,
            } => {
                visit_expr(cond, out, seen);
                for s in then_branch {
                    visit_stmt(s, out, seen);
                }
                if let Some(eb) = else_branch {
                    for s in eb {
                        visit_stmt(s, out, seen);
                    }
                }
            }
            Expr::NodeLiteral { fields, .. } => {
                for (_, e) in fields {
                    visit_expr(e, out, seen);
                }
            }
            Expr::ListLiteral { elements, .. } => {
                for e in elements {
                    visit_expr(e, out, seen);
                }
            }
            _ => {}
        }
    }
    fn visit_stmt(
        s: &Stmt,
        out: &mut Vec<String>,
        seen: &mut std::collections::HashSet<String>,
    ) {
        match s {
            Stmt::Expr(e) | Stmt::Return(e) => visit_expr(e, out, seen),
            Stmt::Instance(i) => visit_expr(&i.value, out, seen),
            Stmt::Assign(a) => visit_expr(&a.value, out, seen),
        }
    }
    for d in &prog.decls {
        match d {
            Decl::Fn(f) => {
                for s in &f.body {
                    visit_stmt(s, &mut out, &mut seen);
                }
            }
            Decl::Instance(i) => visit_expr(&i.value, &mut out, &mut seen),
            _ => {}
        }
    }
    // Always intern these — used by polymorphic print (Display)
    for canned in [" { ", " }", ", ", ": ", "\"", "[", "]", "true", "false"] {
        if seen.insert(canned.into()) {
            out.push(canned.into());
        }
    }
    out
}

/// Collect all node type names + field names used in the program; needed for the
/// auto-derived Display so that print(node) can emit `TypeName { field: value }`.
fn collect_display_strings(
    typed: &TypedProgram,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<String>,
) {
    for (_, info) in &typed.env.nodes {
        if seen.insert(info.name.clone()) {
            out.push(info.name.clone());
        }
        for (fname, _) in &info.fields {
            if seen.insert(fname.clone()) {
                out.push(fname.clone());
            }
        }
    }
    for (_, linfo) in &typed.env.lists {
        if seen.insert(linfo.name.clone()) {
            out.push(linfo.name.clone());
        }
    }
}

#[allow(dead_code)]
struct FnSig {
    type_idx: u32,
    params: Vec<(String, ValType)>,
    return_val: Option<ValType>,
}

const BUMP_GLOBAL: u32 = 0;

pub fn emit(typed: &TypedProgram) -> Result<Vec<u8>, String> {
    let mut module = Module::new();

    let mut types = TypeSection::new();
    let mut imports = ImportSection::new();
    let mut functions = FunctionSection::new();
    let mut exports = ExportSection::new();
    let mut codes = CodeSection::new();
    let mut globals = GlobalSection::new();
    let mut data = DataSection::new();

    let mut fn_indices: HashMap<String, u32> = HashMap::new();
    let mut fn_sigs: HashMap<String, FnSig> = HashMap::new();
    let mut next_fn_idx: u32 = 0;
    let mut next_type_idx: u32 = 0;

    // ---- intern string literals into the data section ----
    // Layout: each string blob starts at an 8-byte-aligned offset, beginning
    // at offset 16 (offset 0 reserved as null). Bump pointer initialized to
    // first byte after the last blob (also 8-byte aligned).
    let mut string_offsets: HashMap<String, u32> = HashMap::new();
    let mut cursor: u32 = 16;
    let mut lits = collect_string_literals(&typed.program);
    {
        let mut seen: std::collections::HashSet<String> = lits.iter().cloned().collect();
        collect_display_strings(typed, &mut seen, &mut lits);
    }
    for s in &lits {
        cursor = align_up(cursor, 8);
        let blob = build_string_blob(s);
        data.active(0, &ConstExpr::i32_const(cursor as i32), blob.iter().copied());
        string_offsets.insert(s.clone(), cursor);
        cursor += blob.len() as u32;
    }
    let bump_init = align_up(cursor, 8);

    // ---- print_int(i64) -> () (was `print`; renamed in the host) ----
    types.ty().function(vec![ValType::I64], vec![]);
    let print_type_idx = next_type_idx;
    next_type_idx += 1;
    imports.import("env", "print", EntityType::Function(print_type_idx));
    fn_indices.insert("__leigh_print_int".into(), next_fn_idx);
    fn_sigs.insert(
        "__leigh_print_int".into(),
        FnSig {
            type_idx: print_type_idx,
            params: vec![("value".into(), ValType::I64)],
            return_val: None,
        },
    );
    next_fn_idx += 1;

    // ---- __leigh_print_str(ptr: i32) -> () ----
    types.ty().function(vec![ValType::I32], vec![]);
    let print_str_type_idx = next_type_idx;
    next_type_idx += 1;
    imports.import(
        "env",
        "__leigh_print_str",
        EntityType::Function(print_str_type_idx),
    );
    fn_indices.insert("__leigh_print_str".into(), next_fn_idx);
    fn_sigs.insert(
        "__leigh_print_str".into(),
        FnSig {
            type_idx: print_str_type_idx,
            params: vec![("ptr".into(), ValType::I32)],
            return_val: None,
        },
    );
    next_fn_idx += 1;

    // ---- __leigh_flush() -> () (writes any pending characters as one stdout line) ----
    types.ty().function(vec![], vec![]);
    let flush_type_idx = next_type_idx;
    next_type_idx += 1;
    imports.import("env", "__leigh_flush", EntityType::Function(flush_type_idx));
    fn_indices.insert("__leigh_flush".into(), next_fn_idx);
    fn_sigs.insert(
        "__leigh_flush".into(),
        FnSig {
            type_idx: flush_type_idx,
            params: vec![],
            return_val: None,
        },
    );
    next_fn_idx += 1;

    // ---- __leigh_hash(node_ptr: i32, type_id: i32, payload_size: i32) -> () ----
    types.ty().function(
        vec![ValType::I32, ValType::I32, ValType::I32],
        vec![],
    );
    let hash_type_idx = next_type_idx;
    next_type_idx += 1;
    imports.import("env", "__leigh_hash", EntityType::Function(hash_type_idx));
    fn_indices.insert("__leigh_hash".into(), next_fn_idx);
    fn_sigs.insert(
        "__leigh_hash".into(),
        FnSig {
            type_idx: hash_type_idx,
            params: vec![
                ("node_ptr".into(), ValType::I32),
                ("type_id".into(), ValType::I32),
                ("payload_size".into(), ValType::I32),
            ],
            return_val: None,
        },
    );
    next_fn_idx += 1;

    // ---- __leigh_rehash_chain(node_ptr: i32) -> () ----
    types.ty().function(vec![ValType::I32], vec![]);
    let rehash_type_idx = next_type_idx;
    next_type_idx += 1;
    imports.import(
        "env",
        "__leigh_rehash_chain",
        EntityType::Function(rehash_type_idx),
    );
    fn_indices.insert("__leigh_rehash_chain".into(), next_fn_idx);
    fn_sigs.insert(
        "__leigh_rehash_chain".into(),
        FnSig {
            type_idx: rehash_type_idx,
            params: vec![("node_ptr".into(), ValType::I32)],
            return_val: None,
        },
    );
    next_fn_idx += 1;

    // ---- user fn signatures ----
    let mut user_fns: Vec<&FnDecl> = Vec::new();
    for d in &typed.program.decls {
        if let Decl::Fn(f) = d {
            user_fns.push(f);
        }
    }

    for f in &user_fns {
        let info = typed
            .env
            .fns
            .get(&f.name)
            .ok_or_else(|| format!("missing fn signature {}", f.name))?;
        let mut params = Vec::new();
        let mut wasm_params = Vec::new();
        for (pname, pty) in &info.params {
            let vt = ty_to_valtype(pty)?;
            params.push((pname.clone(), vt));
            wasm_params.push(vt);
        }
        let ret = match &info.return_ty {
            Ty::Unit => None,
            other => Some(ty_to_valtype(other)?),
        };

        types
            .ty()
            .function(wasm_params, ret.into_iter().collect::<Vec<_>>());
        let tidx = next_type_idx;
        next_type_idx += 1;

        functions.function(tidx);
        fn_indices.insert(f.name.clone(), next_fn_idx);
        fn_sigs.insert(
            f.name.clone(),
            FnSig {
                type_idx: tidx,
                params,
                return_val: ret,
            },
        );
        next_fn_idx += 1;
    }

    // ---- emit fn bodies ----
    for f in &user_fns {
        let body = compile_fn(f, &typed.env, &fn_indices, &fn_sigs, &string_offsets)?;
        codes.function(&body);
    }

    // memory
    let mut memories = wasm_encoder::MemorySection::new();
    memories.memory(MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    exports.export("memory", ExportKind::Memory, 0);

    if let Some(&idx) = fn_indices.get("main") {
        exports.export("main", ExportKind::Func, idx);
    }

    // bump pointer global, initialized to first byte after string blobs.
    globals.global(
        GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        },
        &ConstExpr::i32_const(bump_init as i32),
    );

    module.section(&types);
    module.section(&imports);
    module.section(&functions);
    module.section(&memories);
    module.section(&globals);
    module.section(&exports);
    module.section(&codes);
    module.section(&data);

    Ok(module.finish())
}

fn ty_to_valtype(t: &Ty) -> Result<ValType, String> {
    match t {
        Ty::Integer => Ok(ValType::I64),
        Ty::Bool => Ok(ValType::I32),
        Ty::Float => Ok(ValType::F64),
        Ty::String => Ok(ValType::I32), // ptr to interned blob
        Ty::Node(_) => Ok(ValType::I32),
        Ty::List(_) => Err("list types not yet codegen'd in v0".into()),
        Ty::Unit => Err("unit cannot be a value type".into()),
    }
}

#[allow(dead_code)]
struct FnCtx<'a> {
    env: &'a crate::typecheck::TypeEnv,
    fn_indices: &'a HashMap<String, u32>,
    fn_sigs: &'a HashMap<String, FnSig>,
    string_offsets: &'a HashMap<String, u32>,
    locals: HashMap<String, (u32, ValType)>,
    next_local: u32,
    extra_locals: Vec<ValType>,
    return_ty: Ty,
    /// Track typed scope: identifier -> Ty so field access can pick the right load.
    typed_locals: HashMap<String, Ty>,
}

fn compile_fn(
    f: &FnDecl,
    env: &crate::typecheck::TypeEnv,
    fn_indices: &HashMap<String, u32>,
    fn_sigs: &HashMap<String, FnSig>,
    string_offsets: &HashMap<String, u32>,
) -> Result<Function, String> {
    let info = env
        .fns
        .get(&f.name)
        .ok_or_else(|| format!("missing fn info {}", f.name))?;

    let mut locals = HashMap::new();
    let mut typed_locals = HashMap::new();
    let mut idx = 0u32;
    for (pname, pty) in &info.params {
        let vt = ty_to_valtype(pty)?;
        locals.insert(pname.clone(), (idx, vt));
        typed_locals.insert(pname.clone(), pty.clone());
        idx += 1;
    }

    let mut ctx = FnCtx {
        env,
        fn_indices,
        fn_sigs,
        string_offsets,
        locals,
        next_local: idx,
        extra_locals: Vec::new(),
        return_ty: info.return_ty.clone(),
        typed_locals,
    };

    let mut instrs: Vec<Instruction> = Vec::new();
    for stmt in &f.body {
        compile_stmt(&mut ctx, stmt, &mut instrs)?;
    }
    instrs.push(Instruction::End);

    let mut locals_grouped: Vec<(u32, ValType)> = Vec::new();
    for vt in &ctx.extra_locals {
        if let Some(last) = locals_grouped.last_mut() {
            if last.1 == *vt {
                last.0 += 1;
                continue;
            }
        }
        locals_grouped.push((1, *vt));
    }

    let mut func = Function::new(locals_grouped);
    for ins in &instrs {
        func.instruction(ins);
    }
    Ok(func)
}

fn compile_stmt<'a>(
    ctx: &mut FnCtx,
    s: &Stmt,
    out: &mut Vec<Instruction<'a>>,
) -> Result<(), String> {
    match s {
        Stmt::Expr(e) => {
            let pushed = compile_expr(ctx, e, out)?;
            if pushed.is_some() {
                out.push(Instruction::Drop);
            }
            Ok(())
        }
        Stmt::Instance(inst) => {
            let ty = infer_expr_ty(ctx, &inst.value)?;
            let pushed = compile_expr(ctx, &inst.value, out)?;
            let vt = pushed.ok_or_else(|| {
                format!("instance `{}` has unit value — not assignable", inst.name)
            })?;
            let local_idx = ctx.next_local;
            ctx.next_local += 1;
            ctx.extra_locals.push(vt);
            ctx.locals.insert(inst.name.clone(), (local_idx, vt));
            ctx.typed_locals.insert(inst.name.clone(), ty);
            out.push(Instruction::LocalSet(local_idx));
            Ok(())
        }
        Stmt::Return(e) => {
            compile_expr(ctx, e, out)?;
            out.push(Instruction::Return);
            Ok(())
        }
        Stmt::Assign(a) => compile_assign(ctx, a, out),
    }
}

fn compile_assign<'a>(
    ctx: &mut FnCtx,
    a: &AssignStmt,
    out: &mut Vec<Instruction<'a>>,
) -> Result<(), String> {
    // Walk path to find the *owner* node (the node whose field gets stored).
    // For path = [f1, f2, ..., fn]: owner is the node reached by f1..f_{n-1};
    // the stored field is fn.
    if a.path.is_empty() {
        return Err(format!("can't assign to bare local `{}`", a.root));
    }

    // Resolve types along the path.
    let root_ty = ctx
        .typed_locals
        .get(&a.root)
        .cloned()
        .ok_or_else(|| format!("unknown local `{}`", a.root))?;
    let mut tys: Vec<Ty> = Vec::with_capacity(a.path.len() + 1);
    tys.push(root_ty);
    for fname in &a.path {
        let cur = tys.last().unwrap().clone();
        match cur {
            Ty::Node(ref n) => {
                let info = ctx
                    .env
                    .nodes
                    .get(n)
                    .ok_or_else(|| format!("unknown node `{n}`"))?;
                let ft = info
                    .fields
                    .iter()
                    .find(|(k, _)| k == fname)
                    .map(|(_, t)| t.clone())
                    .ok_or_else(|| format!("no field `{fname}` on `{n}`"))?;
                tys.push(ft);
            }
            other => {
                return Err(format!("can't take `.{fname}` on {other:?}"));
            }
        }
    }

    // Compute owner ptr: load root local, then for each path element except the last,
    // do an i32.load of the child pointer at that field offset.
    let (root_idx, root_vt) = ctx
        .locals
        .get(&a.root)
        .copied()
        .ok_or_else(|| format!("unknown local `{}`", a.root))?;
    if root_vt != ValType::I32 {
        return Err(format!("assignment target root `{}` is not a node", a.root));
    }
    out.push(Instruction::LocalGet(root_idx));

    for i in 0..a.path.len() - 1 {
        let owner_ty = &tys[i];
        let fname = &a.path[i];
        let n = match owner_ty {
            Ty::Node(n) => n,
            _ => return Err("non-node in path".into()),
        };
        let info = ctx
            .env
            .nodes
            .get(n)
            .ok_or_else(|| format!("unknown node `{n}`"))?;
        let pos = info
            .fields
            .iter()
            .position(|(k, _)| k == fname)
            .ok_or_else(|| format!("no field `{fname}` on `{n}`"))?;
        let off = info.field_offsets[pos];
        out.push(Instruction::I32Load(mem_arg(off as u64, 2)));
    }

    // owner ptr is now on the stack. Stash it.
    let owner_local = ctx.next_local;
    ctx.next_local += 1;
    ctx.extra_locals.push(ValType::I32);
    out.push(Instruction::LocalTee(owner_local));

    // Determine the final field's offset and type.
    let last_field = a.path.last().unwrap();
    let owner_ty = &tys[tys.len() - 2];
    let owner_node_name = match owner_ty {
        Ty::Node(n) => n.clone(),
        _ => return Err("assign owner is not a node".into()),
    };
    let owner_info = ctx
        .env
        .nodes
        .get(&owner_node_name)
        .ok_or_else(|| format!("unknown node `{owner_node_name}`"))?
        .clone();
    let field_pos = owner_info
        .fields
        .iter()
        .position(|(k, _)| k == last_field)
        .ok_or_else(|| format!("no field `{last_field}` on `{owner_node_name}`"))?;
    let field_offset = owner_info.field_offsets[field_pos];
    let field_ty = owner_info.fields[field_pos].1.clone();

    // Compile RHS — owner ptr is currently on stack from LocalTee.
    let pushed = compile_expr(ctx, &a.value, out)?
        .ok_or("assignment RHS produced no value")?;
    let expected = ty_to_valtype(&field_ty)?;
    if pushed != expected {
        return Err(format!(
            "assign type mismatch: field {:?}, value {:?}",
            field_ty, pushed
        ));
    }
    emit_store(&field_ty, field_offset, out)?;

    // If the field is a node ptr, also set the new child's parent_ptr to owner.
    if matches!(field_ty, Ty::Node(_)) {
        out.push(Instruction::LocalGet(owner_local));
        out.push(Instruction::I32Load(mem_arg(field_offset as u64, 2)));
        out.push(Instruction::LocalGet(owner_local));
        out.push(Instruction::I32Store(mem_arg(
            HEADER_PARENT_OFFSET as u64,
            2,
        )));
    }

    // Bubble-up rehash from owner.
    out.push(Instruction::LocalGet(owner_local));
    let rehash_idx = *ctx
        .fn_indices
        .get("__leigh_rehash_chain")
        .ok_or("missing __leigh_rehash_chain")?;
    out.push(Instruction::Call(rehash_idx));

    Ok(())
}

fn infer_expr_ty(ctx: &FnCtx, e: &Expr) -> Result<Ty, String> {
    match e {
        Expr::IntLit(_) => Ok(Ty::Integer),
        Expr::BoolLit(_) => Ok(Ty::Bool),
        Expr::FloatLit(_) => Ok(Ty::Float),
        Expr::StringLit(_) => Ok(Ty::String),
        Expr::Ident(n) => ctx
            .typed_locals
            .get(n)
            .cloned()
            .ok_or_else(|| format!("unknown ident `{n}` for typing")),
        Expr::Field(base, fname) => {
            let bt = infer_expr_ty(ctx, base)?;
            if fname == "hash" {
                return Ok(Ty::Integer);
            }
            if fname == "length" && matches!(bt, Ty::List(_)) {
                return Ok(Ty::Integer);
            }
            match bt {
                Ty::Node(n) => {
                    let info = ctx
                        .env
                        .nodes
                        .get(&n)
                        .ok_or_else(|| format!("unknown node `{n}`"))?;
                    info.fields
                        .iter()
                        .find(|(k, _)| k == fname)
                        .map(|(_, t)| t.clone())
                        .ok_or_else(|| format!("node `{n}` has no field `{fname}`"))
                }
                other => Err(format!("can't take `.{fname}` on {other:?}")),
            }
        }
        Expr::Index(base, _) => {
            let bt = infer_expr_ty(ctx, base)?;
            match bt {
                Ty::List(elem) => Ok(*elem),
                other => Err(format!("can't index {other:?}")),
            }
        }
        Expr::Call(name, _) => {
            if name == "print" {
                return Ok(Ty::Unit);
            }
            let sig = ctx
                .env
                .fns
                .get(name)
                .ok_or_else(|| format!("unknown fn `{name}`"))?;
            Ok(sig.return_ty.clone())
        }
        Expr::Binary(op, l, _r) => match op {
            BinOp::Eq | BinOp::Neq | BinOp::Lt | BinOp::Lte | BinOp::Gt | BinOp::Gte => {
                Ok(Ty::Bool)
            }
            _ => infer_expr_ty(ctx, l),
        },
        Expr::NodeLiteral { type_name, .. } => match type_name {
            Some(n) => Ok(Ty::Node(n.clone())),
            None => Err("anon node literal".into()),
        },
        Expr::ListLiteral { type_name, .. } => match type_name {
            Some(n) => {
                let linfo = ctx
                    .env
                    .lists
                    .get(n)
                    .ok_or_else(|| format!("unknown list type `{n}`"))?;
                Ok(Ty::List(Box::new(Ty::Node(linfo.element_node.clone()))))
            }
            None => Err("untyped list literal".into()),
        },
        _ => Err("unsupported expression for type inference at codegen".into()),
    }
}

fn mem_arg(offset: u64, align: u32) -> MemArg {
    MemArg {
        offset,
        align,
        memory_index: 0,
    }
}

fn compile_expr<'a>(
    ctx: &mut FnCtx,
    e: &Expr,
    out: &mut Vec<Instruction<'a>>,
) -> Result<Option<ValType>, String> {
    match e {
        Expr::IntLit(n) => {
            out.push(Instruction::I64Const(*n));
            Ok(Some(ValType::I64))
        }
        Expr::BoolLit(b) => {
            out.push(Instruction::I32Const(if *b { 1 } else { 0 }));
            Ok(Some(ValType::I32))
        }
        Expr::FloatLit(f) => {
            out.push(Instruction::F64Const(*f));
            Ok(Some(ValType::F64))
        }
        Expr::StringLit(s) => {
            let off = *ctx
                .string_offsets
                .get(s)
                .ok_or_else(|| format!("string literal not interned: {s:?}"))?;
            out.push(Instruction::I32Const(off as i32));
            Ok(Some(ValType::I32))
        }
        Expr::Ident(n) => {
            let (idx, vt) = ctx
                .locals
                .get(n)
                .copied()
                .ok_or_else(|| format!("unknown local `{n}` at codegen"))?;
            out.push(Instruction::LocalGet(idx));
            Ok(Some(vt))
        }
        Expr::Field(base, fname) => {
            let base_ty = infer_expr_ty(ctx, base)?;
            // base ptr
            compile_expr(ctx, base, out)?;
            if fname == "hash" {
                // header hash at offset 0
                out.push(Instruction::I64Load(mem_arg(HEADER_HASH_OFFSET as u64, 3)));
                return Ok(Some(ValType::I64));
            }
            if fname == "length" && matches!(base_ty, Ty::List(_)) {
                // length is stored as i32 at payload offset 0 (ptr+16); widen to i64.
                out.push(Instruction::I32Load(mem_arg(16, 2)));
                out.push(Instruction::I64ExtendI32S);
                return Ok(Some(ValType::I64));
            }
            match base_ty {
                Ty::Node(n) => {
                    let info = ctx
                        .env
                        .nodes
                        .get(&n)
                        .ok_or_else(|| format!("unknown node `{n}`"))?;
                    let pos = info
                        .fields
                        .iter()
                        .position(|(k, _)| k == fname)
                        .ok_or_else(|| format!("no field `{fname}` on `{n}`"))?;
                    let field_ty = info.fields[pos].1.clone();
                    let field_offset = info.field_offsets[pos];
                    emit_load(&field_ty, field_offset, out)?;
                    Ok(Some(ty_to_valtype(&field_ty)?))
                }
                other => Err(format!("field access on non-node {other:?}")),
            }
        }
        Expr::Call(name, args) => {
            if name == "print" {
                if args.len() != 1 {
                    return Err(format!("print expects 1 arg, got {}", args.len()));
                }
                let arg_ty = infer_expr_ty(ctx, &args[0])?;
                emit_print(ctx, &args[0], &arg_ty, out)?;
                Ok(None)
            } else {
                for a in args {
                    compile_expr(ctx, a, out)?;
                }
                let idx = *ctx
                    .fn_indices
                    .get(name)
                    .ok_or_else(|| format!("unknown fn `{name}` at codegen"))?;
                out.push(Instruction::Call(idx));
                let sig = ctx
                    .fn_sigs
                    .get(name)
                    .ok_or_else(|| format!("missing sig `{name}`"))?;
                Ok(sig.return_val)
            }
        }
        Expr::Binary(op, l, r) => {
            let lt = compile_expr(ctx, l, out)?.ok_or("binary lhs has no value")?;
            let rt = compile_expr(ctx, r, out)?.ok_or("binary rhs has no value")?;
            if lt != rt {
                return Err(format!("binary operand type mismatch {:?} {:?}", lt, rt));
            }
            let (ins, result) = match (op, lt) {
                (BinOp::Add, ValType::I64) => (Instruction::I64Add, ValType::I64),
                (BinOp::Sub, ValType::I64) => (Instruction::I64Sub, ValType::I64),
                (BinOp::Mul, ValType::I64) => (Instruction::I64Mul, ValType::I64),
                (BinOp::Div, ValType::I64) => (Instruction::I64DivS, ValType::I64),
                (BinOp::Eq, ValType::I64) => (Instruction::I64Eq, ValType::I32),
                (BinOp::Neq, ValType::I64) => (Instruction::I64Ne, ValType::I32),
                (BinOp::Lt, ValType::I64) => (Instruction::I64LtS, ValType::I32),
                (BinOp::Lte, ValType::I64) => (Instruction::I64LeS, ValType::I32),
                (BinOp::Gt, ValType::I64) => (Instruction::I64GtS, ValType::I32),
                (BinOp::Gte, ValType::I64) => (Instruction::I64GeS, ValType::I32),
                (BinOp::Add, ValType::F64) => (Instruction::F64Add, ValType::F64),
                (BinOp::Sub, ValType::F64) => (Instruction::F64Sub, ValType::F64),
                (BinOp::Mul, ValType::F64) => (Instruction::F64Mul, ValType::F64),
                (BinOp::Div, ValType::F64) => (Instruction::F64Div, ValType::F64),
                _ => return Err(format!("unsupported binary {:?} on {:?}", op, lt)),
            };
            out.push(ins);
            Ok(Some(result))
        }
        Expr::If {
            cond,
            then_branch,
            else_branch,
        } => {
            compile_expr(ctx, cond, out)?;
            let bt = BlockType::Empty;
            out.push(Instruction::If(bt));
            for s in then_branch {
                compile_stmt(ctx, s, out)?;
            }
            if let Some(eb) = else_branch {
                out.push(Instruction::Else);
                for s in eb {
                    compile_stmt(ctx, s, out)?;
                }
            }
            out.push(Instruction::End);
            Ok(None)
        }
        Expr::NodeLiteral { type_name, fields } => {
            let n = type_name
                .as_ref()
                .ok_or("anon node literals not yet codegen'd")?;
            let info = ctx
                .env
                .nodes
                .get(n)
                .ok_or_else(|| format!("unknown node `{n}`"))?
                .clone();
            compile_node_literal(ctx, &info, fields, out)?;
            Ok(Some(ValType::I32))
        }
        Expr::ListLiteral { type_name, elements } => {
            let n = type_name
                .as_ref()
                .ok_or("untyped list literal not yet codegen'd")?;
            let linfo = ctx
                .env
                .lists
                .get(n)
                .ok_or_else(|| format!("unknown list type `{n}`"))?
                .clone();
            compile_list_literal(ctx, &linfo, elements, out)?;
            Ok(Some(ValType::I32))
        }
        Expr::Index(base, idx) => {
            // Lists store length at payload offset 0 (so node base + 16),
            // pointers at base + 20 + i*4.
            let base_ty = infer_expr_ty(ctx, base)?;
            let elem_ty = match &base_ty {
                Ty::List(inner) => (**inner).clone(),
                other => return Err(format!("can't index {other:?}")),
            };
            // address = base + 20 + i*4
            compile_expr(ctx, base, out)?;
            compile_expr(ctx, idx, out)?;
            // i is i64; truncate to i32 (assumes index fits — fine for v0)
            out.push(Instruction::I32WrapI64);
            out.push(Instruction::I32Const(4));
            out.push(Instruction::I32Mul);
            out.push(Instruction::I32Add);
            // load child pointer at offset 20 from base
            out.push(Instruction::I32Load(mem_arg(20, 2)));
            // The element is always stored as a node pointer; if the element type
            // is a primitive-wrapper we still return the wrapper node ptr.
            let _ = elem_ty;
            Ok(Some(ValType::I32))
        }
        Expr::ShorthandValue(_) => Err("shorthand-value not lowered".into()),
    }
}

fn emit_load<'a>(ty: &Ty, offset: u32, out: &mut Vec<Instruction<'a>>) -> Result<(), String> {
    match ty {
        Ty::Integer => out.push(Instruction::I64Load(mem_arg(offset as u64, 3))),
        Ty::Float => out.push(Instruction::F64Load(mem_arg(offset as u64, 3))),
        Ty::Bool => out.push(Instruction::I32Load(mem_arg(offset as u64, 2))),
        Ty::Node(_) | Ty::String => out.push(Instruction::I32Load(mem_arg(offset as u64, 2))),
        other => return Err(format!("can't load {other:?} yet")),
    }
    Ok(())
}

fn emit_store<'a>(ty: &Ty, offset: u32, out: &mut Vec<Instruction<'a>>) -> Result<(), String> {
    match ty {
        Ty::Integer => out.push(Instruction::I64Store(mem_arg(offset as u64, 3))),
        Ty::Float => out.push(Instruction::F64Store(mem_arg(offset as u64, 3))),
        Ty::Bool => out.push(Instruction::I32Store(mem_arg(offset as u64, 2))),
        Ty::Node(_) | Ty::String => out.push(Instruction::I32Store(mem_arg(offset as u64, 2))),
        other => return Err(format!("can't store {other:?} yet")),
    }
    Ok(())
}

/// Allocate `total_size` bytes and leave the resulting pointer on the stack.
/// Implementation:
///   ptr = global.get bump
///   global.set bump (ptr + size)
///   ptr  // already on stack
fn emit_alloc<'a>(total_size: u32, out: &mut Vec<Instruction<'a>>) -> Result<u32, String> {
    out.push(Instruction::GlobalGet(BUMP_GLOBAL));
    out.push(Instruction::GlobalGet(BUMP_GLOBAL));
    out.push(Instruction::I32Const(total_size as i32));
    out.push(Instruction::I32Add);
    out.push(Instruction::GlobalSet(BUMP_GLOBAL));
    Ok(total_size)
}

fn compile_node_literal<'a>(
    ctx: &mut FnCtx,
    info: &NodeInfo,
    fields: &[(String, Expr)],
    out: &mut Vec<Instruction<'a>>,
) -> Result<(), String> {
    let total_size = HEADER_SIZE + info.payload_size;

    // alloc -> ptr on stack
    emit_alloc(total_size, out)?;

    // stash ptr in a fresh local so we can reuse it
    let ptr_local = ctx.next_local;
    ctx.next_local += 1;
    ctx.extra_locals.push(ValType::I32);
    out.push(Instruction::LocalSet(ptr_local));

    // write header.parent = 0
    out.push(Instruction::LocalGet(ptr_local));
    out.push(Instruction::I32Const(0));
    out.push(Instruction::I32Store(mem_arg(
        HEADER_PARENT_OFFSET as u64,
        2,
    )));

    // write header.type_id
    out.push(Instruction::LocalGet(ptr_local));
    out.push(Instruction::I32Const(info.type_id as i32));
    out.push(Instruction::I32Store(mem_arg(
        HEADER_TYPE_ID_OFFSET as u64,
        2,
    )));

    // write each field
    for (i, (decl_name, decl_ty)) in info.fields.iter().enumerate() {
        let field_offset = info.field_offsets[i];
        // find the matching expression by name
        let expr = fields
            .iter()
            .find(|(k, _)| k == decl_name)
            .map(|(_, e)| e)
            .ok_or_else(|| format!("missing field `{decl_name}` in node literal"))?;
        out.push(Instruction::LocalGet(ptr_local));
        let pushed = compile_expr(ctx, expr, out)?
            .ok_or_else(|| format!("field `{decl_name}` had no value"))?;
        let expected = ty_to_valtype(decl_ty)?;
        if pushed != expected {
            return Err(format!(
                "field `{decl_name}` value type mismatch (got {:?}, want {:?})",
                pushed, expected
            ));
        }
        emit_store(decl_ty, field_offset, out)?;

        // For node-typed fields, set the child's parent_ptr to this node.
        if matches!(decl_ty, Ty::Node(_)) {
            // load the child ptr we just stored
            out.push(Instruction::LocalGet(ptr_local));
            out.push(Instruction::I32Load(mem_arg(field_offset as u64, 2)));
            out.push(Instruction::LocalGet(ptr_local));
            out.push(Instruction::I32Store(mem_arg(
                HEADER_PARENT_OFFSET as u64,
                2,
            )));
        }
    }

    // call __leigh_hash(ptr, type_id, payload_size)
    out.push(Instruction::LocalGet(ptr_local));
    out.push(Instruction::I32Const(info.type_id as i32));
    out.push(Instruction::I32Const(info.payload_size as i32));
    let hash_idx = *ctx
        .fn_indices
        .get("__leigh_hash")
        .ok_or("missing __leigh_hash")?;
    out.push(Instruction::Call(hash_idx));

    // leave ptr on stack as the value of the literal
    out.push(Instruction::LocalGet(ptr_local));
    Ok(())
}

/// Compile a list literal `MyList[e1, e2, ...]`. Layout:
///   [hash:8][parent:4][type_id:4][length:4][ptr0:4][ptr1:4]...
/// Element pointers always point at hash-bearing nodes — primitives are
/// auto-wrapped into the synthesized single-value node type.
fn compile_list_literal<'a>(
    ctx: &mut FnCtx,
    linfo: &crate::typecheck::ListInfo,
    elements: &[Expr],
    out: &mut Vec<Instruction<'a>>,
) -> Result<(), String> {
    let length = elements.len() as u32;
    let total_size = HEADER_SIZE + 4 + 4 * length;

    emit_alloc(total_size, out)?;

    let ptr_local = ctx.next_local;
    ctx.next_local += 1;
    ctx.extra_locals.push(ValType::I32);
    out.push(Instruction::LocalSet(ptr_local));

    // header.parent = 0
    out.push(Instruction::LocalGet(ptr_local));
    out.push(Instruction::I32Const(0));
    out.push(Instruction::I32Store(mem_arg(
        HEADER_PARENT_OFFSET as u64,
        2,
    )));

    // header.type_id
    out.push(Instruction::LocalGet(ptr_local));
    out.push(Instruction::I32Const(linfo.type_id as i32));
    out.push(Instruction::I32Store(mem_arg(
        HEADER_TYPE_ID_OFFSET as u64,
        2,
    )));

    // length at payload offset 0 (i.e., ptr+16)
    out.push(Instruction::LocalGet(ptr_local));
    out.push(Instruction::I32Const(length as i32));
    out.push(Instruction::I32Store(mem_arg(16, 2)));

    // Look up the element node info (auto-wrap or user-declared).
    let elem_info = ctx
        .env
        .nodes
        .get(&linfo.element_node)
        .ok_or_else(|| format!("missing element node info `{}`", linfo.element_node))?
        .clone();
    let is_wrapper = matches!(
        linfo.element_node.as_str(),
        "Integer" | "Float" | "Bool" | "String"
    );

    for (i, expr) in elements.iter().enumerate() {
        let elem_offset: u32 = 20 + (i as u32) * 4;

        // Decide whether this element needs auto-wrapping. Auto-wrap when:
        //   - the list element type is a primitive wrapper (`Integer` etc.), AND
        //   - the element expression's static type is the corresponding primitive
        //     (not already a wrapper node).
        let elem_static_ty = infer_expr_ty(ctx, expr).ok();
        let needs_auto_wrap = is_wrapper
            && match (linfo.element_node.as_str(), elem_static_ty.as_ref()) {
                ("Integer", Some(Ty::Integer)) => true,
                ("Float", Some(Ty::Float)) => true,
                ("Bool", Some(Ty::Bool)) => true,
                ("String", Some(Ty::String)) => true,
                _ => false,
            };

        if needs_auto_wrap {
            let node_lit = Expr::NodeLiteral {
                type_name: Some(linfo.element_node.clone()),
                fields: vec![("value".into(), expr.clone())],
            };
            out.push(Instruction::LocalGet(ptr_local));
            compile_expr(ctx, &node_lit, out)?;
            out.push(Instruction::I32Store(mem_arg(elem_offset as u64, 2)));
        } else {
            out.push(Instruction::LocalGet(ptr_local));
            let pushed = compile_expr(ctx, expr, out)?
                .ok_or("list element produced no value")?;
            if pushed != ValType::I32 {
                return Err("list element must be a node pointer".into());
            }
            out.push(Instruction::I32Store(mem_arg(elem_offset as u64, 2)));
        }

        // Set the just-stored child's parent_ptr to this list.
        out.push(Instruction::LocalGet(ptr_local));
        out.push(Instruction::I32Load(mem_arg(elem_offset as u64, 2)));
        out.push(Instruction::LocalGet(ptr_local));
        out.push(Instruction::I32Store(mem_arg(
            HEADER_PARENT_OFFSET as u64,
            2,
        )));
    }

    let _ = elem_info;

    // Hash: payload_size = 4 (length) + 4*length (pointers)
    let payload_size = 4 + 4 * length;
    out.push(Instruction::LocalGet(ptr_local));
    out.push(Instruction::I32Const(linfo.type_id as i32));
    out.push(Instruction::I32Const(payload_size as i32));
    let hash_idx = *ctx
        .fn_indices
        .get("__leigh_hash")
        .ok_or("missing __leigh_hash")?;
    out.push(Instruction::Call(hash_idx));

    out.push(Instruction::LocalGet(ptr_local));
    Ok(())
}

// Suppress unused-warnings for now
#[allow(dead_code)]
fn _unused(_: u32) {
    let _ = ty_size_bytes(&Ty::Integer);
}

/// Emit code for `print(expr)`. Pushes the value pieces into the host buffer,
/// then calls __leigh_flush to emit one stdout line.
fn emit_print<'a>(
    ctx: &mut FnCtx,
    expr: &Expr,
    ty: &Ty,
    out: &mut Vec<Instruction<'a>>,
) -> Result<(), String> {
    emit_print_value(ctx, expr, ty, out)?;
    let flush_idx = *ctx
        .fn_indices
        .get("__leigh_flush")
        .ok_or("missing __leigh_flush")?;
    out.push(Instruction::Call(flush_idx));
    Ok(())
}

/// Emit code that appends `expr`'s formatted bytes to the host buffer (no flush).
fn emit_print_value<'a>(
    ctx: &mut FnCtx,
    expr: &Expr,
    ty: &Ty,
    out: &mut Vec<Instruction<'a>>,
) -> Result<(), String> {
    match ty {
        Ty::Integer => {
            compile_expr(ctx, expr, out)?;
            let idx = *ctx
                .fn_indices
                .get("__leigh_print_int")
                .ok_or("missing __leigh_print_int")?;
            out.push(Instruction::Call(idx));
            Ok(())
        }
        Ty::Bool => {
            // print bool as the literal text "true" / "false"
            compile_expr(ctx, expr, out)?;
            out.push(Instruction::If(BlockType::Empty));
            emit_str_const(ctx, "true", out)?;
            out.push(Instruction::Else);
            emit_str_const(ctx, "false", out)?;
            out.push(Instruction::End);
            Ok(())
        }
        Ty::String => {
            compile_expr(ctx, expr, out)?;
            let idx = *ctx
                .fn_indices
                .get("__leigh_print_str")
                .ok_or("missing __leigh_print_str")?;
            out.push(Instruction::Call(idx));
            Ok(())
        }
        Ty::Node(n) => {
            // Display-style: TypeName { field1: value1, field2: value2 }
            // We need to evaluate `expr` once, stash in a local, then access fields.
            let info = ctx
                .env
                .nodes
                .get(n)
                .ok_or_else(|| format!("unknown node `{n}`"))?
                .clone();

            // ptr to the node, stash
            let pushed = compile_expr(ctx, expr, out)?
                .ok_or("node expression had no value for print")?;
            if pushed != ValType::I32 {
                return Err("node print: expected i32 ptr".into());
            }
            let ptr_local = ctx.next_local;
            ctx.next_local += 1;
            ctx.extra_locals.push(ValType::I32);
            out.push(Instruction::LocalSet(ptr_local));

            // Type name
            emit_str_const(ctx, n, out)?;

            // " { "
            emit_str_const(ctx, " { ", out)?;

            for (i, (fname, fty)) in info.fields.iter().enumerate() {
                if i > 0 {
                    emit_str_const(ctx, ", ", out)?;
                }
                emit_str_const(ctx, fname, out)?;
                emit_str_const(ctx, ": ", out)?;

                // Read the field value off the node and recursively format it.
                // For string and node fields, we need to wrap things specially:
                //   string field -> show quoted contents
                //   node field   -> recurse (Display)
                let field_offset = info.field_offsets[i];
                match fty {
                    Ty::Integer => {
                        out.push(Instruction::LocalGet(ptr_local));
                        out.push(Instruction::I64Load(mem_arg(field_offset as u64, 3)));
                        let idx = *ctx
                            .fn_indices
                            .get("__leigh_print_int")
                            .ok_or("missing __leigh_print_int")?;
                        out.push(Instruction::Call(idx));
                    }
                    Ty::Bool => {
                        out.push(Instruction::LocalGet(ptr_local));
                        out.push(Instruction::I32Load(mem_arg(field_offset as u64, 2)));
                        out.push(Instruction::If(BlockType::Empty));
                        emit_str_const(ctx, "true", out)?;
                        out.push(Instruction::Else);
                        emit_str_const(ctx, "false", out)?;
                        out.push(Instruction::End);
                    }
                    Ty::Float => {
                        // No float printer yet — for v0 we widen by reinterpret? Instead skip.
                        return Err("Display for float not yet implemented".into());
                    }
                    Ty::String => {
                        // Wrap contents in quotes for clarity.
                        emit_str_const(ctx, "\"", out)?;
                        out.push(Instruction::LocalGet(ptr_local));
                        out.push(Instruction::I32Load(mem_arg(field_offset as u64, 2)));
                        let idx = *ctx
                            .fn_indices
                            .get("__leigh_print_str")
                            .ok_or("missing __leigh_print_str")?;
                        out.push(Instruction::Call(idx));
                        emit_str_const(ctx, "\"", out)?;
                    }
                    Ty::Node(_inner) => {
                        // recurse; use a synthesized "load this field" expression.
                        let synth = Expr::Field(Box::new(expr.clone()), fname.clone());
                        emit_print_value(ctx, &synth, fty, out)?;
                    }
                    Ty::List(_) => {
                        let synth = Expr::Field(Box::new(expr.clone()), fname.clone());
                        emit_print_value(ctx, &synth, fty, out)?;
                    }
                    other => {
                        return Err(format!("Display for {other:?} not yet implemented"));
                    }
                }
            }

            emit_str_const(ctx, " }", out)?;
            Ok(())
        }
        Ty::List(elem_ty) => {
            // Render `ListTypeName[elem0, elem1, ...]` using a wasm loop:
            //   ptr = <expr>
            //   length = i32.load offset=16 (ptr)
            //   print TypeName + "["
            //   i = 0
            //   loop:
            //     if i == length: break
            //     if i > 0: print ", "
            //     elem = i32.load offset=(20 + i*4) ptr
            //     emit_print_value(elem, *elem_ty)
            //     i += 1
            //   print "]"

            // Need the list type name. Recover from the static expression type,
            // which is not on the AST — but we can pull it from the env if expr
            // is a literal or local. Simplest: re-infer.
            let list_type_name = {
                // Walk back to find the user-facing name. We get the static type
                // through infer_expr_ty; List<elem> doesn't carry the user name,
                // so we look it up by element_node match.
                let mut found = None;
                for (lname, linfo) in &ctx.env.lists {
                    if let Ty::Node(en) = &**elem_ty {
                        if &linfo.element_node == en {
                            found = Some(lname.clone());
                            break;
                        }
                    }
                }
                found.unwrap_or_else(|| "List".into())
            };

            // ptr stash
            let pushed = compile_expr(ctx, expr, out)?
                .ok_or("list expression had no value for print")?;
            if pushed != ValType::I32 {
                return Err("list print: expected i32 ptr".into());
            }
            let ptr_local = ctx.next_local;
            ctx.next_local += 1;
            ctx.extra_locals.push(ValType::I32);
            out.push(Instruction::LocalSet(ptr_local));

            // length
            let len_local = ctx.next_local;
            ctx.next_local += 1;
            ctx.extra_locals.push(ValType::I32);
            out.push(Instruction::LocalGet(ptr_local));
            out.push(Instruction::I32Load(mem_arg(16, 2)));
            out.push(Instruction::LocalSet(len_local));

            emit_str_const(ctx, &list_type_name, out)?;
            emit_str_const(ctx, "[", out)?;

            let i_local = ctx.next_local;
            ctx.next_local += 1;
            ctx.extra_locals.push(ValType::I32);
            out.push(Instruction::I32Const(0));
            out.push(Instruction::LocalSet(i_local));

            // block { loop { br_if 1 (i == len); ...; i++; br 0 } }
            out.push(Instruction::Block(BlockType::Empty));
            out.push(Instruction::Loop(BlockType::Empty));

            // if i == len: break out of block (depth 1)
            out.push(Instruction::LocalGet(i_local));
            out.push(Instruction::LocalGet(len_local));
            out.push(Instruction::I32Eq);
            out.push(Instruction::BrIf(1));

            // if i > 0: print ", "
            out.push(Instruction::LocalGet(i_local));
            out.push(Instruction::I32Const(0));
            out.push(Instruction::I32Ne);
            out.push(Instruction::If(BlockType::Empty));
            emit_str_const(ctx, ", ", out)?;
            out.push(Instruction::End);

            // Compute element ptr: elem = i32.load offset=20 ((ptr) + i*4)
            // We emit the elem load inline, stash in a local, then call the
            // recursive emit_print_value via a synthesized Index expression.
            // Simplest: synthesize `expr[i_as_integer]` — but `i` is i32 here.
            // Rather than fight the AST, do the load directly + emit a helper.
            out.push(Instruction::LocalGet(ptr_local));
            out.push(Instruction::LocalGet(i_local));
            out.push(Instruction::I32Const(4));
            out.push(Instruction::I32Mul);
            out.push(Instruction::I32Add);
            out.push(Instruction::I32Load(mem_arg(20, 2)));
            // elem ptr is on the stack; emit print for the static element type.
            // We synthesize an Ident that we know returns this ptr — but we don't
            // have an AST node for "the value already on the stack." Workaround:
            // store into a temp local, then synthesize an Ident that maps to it.
            let elem_local = ctx.next_local;
            ctx.next_local += 1;
            ctx.extra_locals.push(ValType::I32);
            out.push(Instruction::LocalSet(elem_local));
            // Inject a synthetic local binding so we can reference it via Ident.
            let elem_ident = format!("__leigh_print_list_elem_{}", elem_local);
            ctx.locals
                .insert(elem_ident.clone(), (elem_local, ValType::I32));
            ctx.typed_locals
                .insert(elem_ident.clone(), (**elem_ty).clone());
            emit_print_value(
                ctx,
                &Expr::Ident(elem_ident.clone()),
                elem_ty,
                out,
            )?;

            // i += 1
            out.push(Instruction::LocalGet(i_local));
            out.push(Instruction::I32Const(1));
            out.push(Instruction::I32Add);
            out.push(Instruction::LocalSet(i_local));

            // br 0 (back to loop top)
            out.push(Instruction::Br(0));

            out.push(Instruction::End); // end loop
            out.push(Instruction::End); // end block

            emit_str_const(ctx, "]", out)?;
            Ok(())
        }
        other => Err(format!("can't print {other:?}")),
    }
}

fn emit_str_const<'a>(
    ctx: &FnCtx,
    s: &str,
    out: &mut Vec<Instruction<'a>>,
) -> Result<(), String> {
    let off = *ctx
        .string_offsets
        .get(s)
        .ok_or_else(|| format!("string literal not interned: {s:?}"))?;
    out.push(Instruction::I32Const(off as i32));
    let idx = *ctx
        .fn_indices
        .get("__leigh_print_str")
        .ok_or("missing __leigh_print_str")?;
    out.push(Instruction::Call(idx));
    Ok(())
}
