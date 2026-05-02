//! AST normalization pass. Runs between parse and typecheck.
//!
//! Currently does one thing: rewrites positional node literals (single bare
//! expression in braces) into named-field literals using the target node type's
//! sole field name. This is the `Foo { value_expr }` shorthand.

use crate::ast::*;
use std::collections::{HashMap, HashSet};

const POSITIONAL_SENTINEL: &str = "__positional";

struct NormCtx {
    single_field_node: HashMap<String, String>,
    list_types: HashSet<String>,
}

fn build_ctx(prog: &Program) -> NormCtx {
    let mut single_field_node = HashMap::new();
    let mut list_types = HashSet::new();

    // Built-in primitive wrapper node types are always single-field.
    for n in ["Integer", "Float", "Bool", "String"] {
        single_field_node.insert(n.into(), "value".into());
    }

    for d in &prog.decls {
        match d {
            Decl::Node(n) if n.fields.len() == 1 => {
                single_field_node.insert(n.name.clone(), n.fields[0].name.clone());
            }
            Decl::List(l) => {
                list_types.insert(l.name.clone());
            }
            _ => {}
        }
    }
    NormCtx {
        single_field_node,
        list_types,
    }
}

pub fn normalize(mut prog: Program) -> Result<Program, String> {
    let ctx = build_ctx(&prog);
    for d in &mut prog.decls {
        match d {
            Decl::Fn(f) => {
                for s in &mut f.body {
                    norm_stmt(s, &ctx)?;
                }
            }
            Decl::Instance(inst) => norm_expr(&mut inst.value, &ctx)?,
            _ => {}
        }
    }
    Ok(prog)
}

fn norm_stmt(s: &mut Stmt, ctx: &NormCtx) -> Result<(), String> {
    match s {
        Stmt::Expr(e) => norm_expr(e, ctx),
        Stmt::Return(e) => norm_expr(e, ctx),
        Stmt::Instance(i) => norm_expr(&mut i.value, ctx),
        Stmt::Assign(a) => norm_expr(&mut a.value, ctx),
    }
}

fn norm_expr(e: &mut Expr, ctx: &NormCtx) -> Result<(), String> {
    // Pre-rewrite: `ListLiteral { type_name: Some(name), elements: [idx] }` where
    // `name` is NOT a registered list type → treat as `Index(Ident(name), idx)`.
    // (Single-arg form is the only ambiguity; multi-arg `xs[a, b]` isn't valid syntax
    //  for indexing anyway.)
    if let Expr::ListLiteral {
        type_name: Some(n),
        elements,
    } = e
    {
        if !ctx.list_types.contains(n) && elements.len() == 1 {
            let idx = std::mem::replace(&mut elements[0], Expr::IntLit(0));
            *e = Expr::Index(Box::new(Expr::Ident(n.clone())), Box::new(idx));
            // Continue normalization on the new shape.
            return norm_expr(e, ctx);
        }
    }

    match e {
        Expr::IntLit(_)
        | Expr::FloatLit(_)
        | Expr::BoolLit(_)
        | Expr::StringLit(_)
        | Expr::Ident(_) => Ok(()),
        Expr::Field(b, _) => norm_expr(b, ctx),
        Expr::Index(b, i) => {
            norm_expr(b, ctx)?;
            norm_expr(i, ctx)
        }
        Expr::Call(_, args) => {
            for a in args {
                norm_expr(a, ctx)?;
            }
            Ok(())
        }
        Expr::Binary(_, l, r) => {
            norm_expr(l, ctx)?;
            norm_expr(r, ctx)
        }
        Expr::If {
            cond,
            then_branch,
            else_branch,
        } => {
            norm_expr(cond, ctx)?;
            for s in then_branch {
                norm_stmt(s, ctx)?;
            }
            if let Some(eb) = else_branch {
                for s in eb {
                    norm_stmt(s, ctx)?;
                }
            }
            Ok(())
        }
        Expr::NodeLiteral { type_name, fields } => {
            if fields.len() == 1 && fields[0].0 == POSITIONAL_SENTINEL {
                let real = match type_name {
                    Some(n) => ctx.single_field_node.get(n).ok_or_else(|| {
                        format!(
                            "positional shorthand requires `{n}` to have exactly one field",
                        )
                    })?,
                    None => return Err("positional shorthand requires a named type".into()),
                };
                fields[0].0 = real.clone();
            }
            for (_, fe) in fields {
                norm_expr(fe, ctx)?;
            }
            Ok(())
        }
        Expr::ListLiteral { elements, .. } => {
            for e in elements {
                norm_expr(e, ctx)?;
            }
            Ok(())
        }
        Expr::ShorthandValue(b) => norm_expr(b, ctx),
    }
}
