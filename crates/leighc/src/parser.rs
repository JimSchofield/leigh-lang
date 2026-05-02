use crate::ast::*;
use crate::lexer::{Spanned as TokSpan, Token};

struct Parser<'a> {
    toks: &'a [TokSpan],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(toks: &'a [TokSpan]) -> Self {
        Self { toks, pos: 0 }
    }

    fn peek(&self) -> Option<&Token> {
        self.toks.get(self.pos).map(|s| &s.tok)
    }

    fn peek_at(&self, off: usize) -> Option<&Token> {
        self.toks.get(self.pos + off).map(|s| &s.tok)
    }

    fn bump(&mut self) -> Option<&'a TokSpan> {
        let t = self.toks.get(self.pos)?;
        self.pos += 1;
        Some(t)
    }

    fn expect(&mut self, want: &Token) -> Result<(), String> {
        match self.peek() {
            Some(t) if std::mem::discriminant(t) == std::mem::discriminant(want) => {
                self.bump();
                Ok(())
            }
            other => Err(format!("expected {:?}, got {:?}", want, other)),
        }
    }

    fn at_end(&self) -> bool {
        self.pos >= self.toks.len()
    }

    /// Look ahead: is the upcoming `{ ... }` a fn param block (i.e. followed by `:` after `}`)?
    fn lookahead_is_param_block(&self) -> bool {
        if !matches!(self.peek(), Some(Token::LBrace)) {
            return false;
        }
        let mut depth: i32 = 0;
        let mut i = self.pos;
        while i < self.toks.len() {
            match &self.toks[i].tok {
                Token::LBrace => depth += 1,
                Token::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        // peek next
                        return matches!(
                            self.toks.get(i + 1).map(|s| &s.tok),
                            Some(Token::Colon)
                        );
                    }
                }
                _ => {}
            }
            i += 1;
        }
        false
    }

    fn parse_program(&mut self) -> Result<Program, String> {
        let mut decls = Vec::new();
        while !self.at_end() {
            decls.push(self.parse_decl()?);
        }
        Ok(Program { decls })
    }

    fn parse_decl(&mut self) -> Result<Decl, String> {
        match self.peek() {
            Some(Token::Node) => self.parse_node_decl().map(Decl::Node),
            Some(Token::List) => self.parse_list_decl().map(Decl::List),
            Some(Token::Fn) => self.parse_fn_decl().map(Decl::Fn),
            Some(Token::Ident(_)) => {
                // Top-level instance: `Name : <expr>` or `Name { ... }` or `Name [ ... ]`
                self.parse_instance_decl().map(Decl::Instance)
            }
            other => Err(format!("expected declaration, got {:?}", other)),
        }
    }

    fn parse_node_decl(&mut self) -> Result<NodeDecl, String> {
        self.expect(&Token::Node)?;
        let name = self.parse_ident_or_anon()?;

        // Two forms:
        //   node X: T            (shorthand for `node X { value: T }`)
        //   node X { f: T, ... }
        if matches!(self.peek(), Some(Token::Colon)) {
            self.bump();
            let ty = self.parse_type()?;
            return Ok(NodeDecl {
                name,
                fields: vec![FieldDecl {
                    name: "value".into(),
                    ty,
                }],
            });
        }

        self.expect(&Token::LBrace)?;
        let mut fields = Vec::new();
        while !matches!(self.peek(), Some(Token::RBrace) | None) {
            let fname = self.parse_ident()?;
            self.expect(&Token::Colon)?;
            let fty = self.parse_type()?;
            fields.push(FieldDecl {
                name: fname,
                ty: fty,
            });
            if matches!(self.peek(), Some(Token::Comma)) {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(&Token::RBrace)?;
        Ok(NodeDecl { name, fields })
    }

    fn parse_list_decl(&mut self) -> Result<ListDecl, String> {
        self.expect(&Token::List)?;
        let name = self.parse_ident()?;
        // expect `<`
        if !matches!(self.peek(), Some(Token::Lt)) {
            return Err("expected `<` after list name".into());
        }
        self.bump();
        let element = self.parse_type()?;
        if !matches!(self.peek(), Some(Token::Gt)) {
            return Err("expected `>` to close list type".into());
        }
        self.bump();
        Ok(ListDecl { name, element })
    }

    fn parse_fn_decl(&mut self) -> Result<FnDecl, String> {
        self.expect(&Token::Fn)?;
        let name = self.parse_ident()?;

        // params: zero or more `{ f1, f2, ... }: TypeName`, separated by commas.
        // A function with no params goes straight to `->` or `{`.
        let mut params = Vec::new();
        if matches!(self.peek(), Some(Token::LBrace)) {
            // Look one ahead: `{` could be the body for a no-param no-return fn.
            // Heuristic: if the brace contains `field: type` pairs ending with `}: Type`,
            // it's a param. We disambiguate by trying: a param block is `{ idents... }: Type`.
            // For v0 we keep it simple: if the next token after `{ ... }` is `:`, treat as param.
            // If the user wants a no-param fn, they write `fn name -> RetTy { ... }` or `fn name { ... }`.
            // To keep the grammar unambiguous: a no-param fn has its body brace IMMEDIATELY,
            // and we tell them apart by scanning for `}: ` after the open brace.
            if self.lookahead_is_param_block() {
                loop {
                    self.expect(&Token::LBrace)?;
                    let mut fields = Vec::new();
                    while !matches!(self.peek(), Some(Token::RBrace) | None) {
                        fields.push(self.parse_ident()?);
                        if matches!(self.peek(), Some(Token::Comma)) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    self.expect(&Token::RBrace)?;
                    self.expect(&Token::Colon)?;
                    let ty = self.parse_type()?;
                    params.push(FnParam { fields, ty });

                    if matches!(self.peek(), Some(Token::Comma)) {
                        self.bump();
                        continue;
                    }
                    break;
                }
            }
        }

        // optional return: `-> Type`
        let return_ty = if matches!(self.peek(), Some(Token::Arrow)) {
            self.bump();
            // Return can be a type OR can be omitted with body block following.
            // Disambiguate: if next token is `{` and the token after looks like an expr, it's the body.
            // For v0, require explicit return type before body unless body follows directly.
            if matches!(self.peek(), Some(Token::LBrace)) {
                // body, no return type
                None
            } else {
                Some(self.parse_type()?)
            }
        } else {
            None
        };

        // body
        self.expect(&Token::LBrace)?;
        let body = self.parse_stmts_until_rbrace()?;
        self.expect(&Token::RBrace)?;

        Ok(FnDecl {
            name,
            params,
            return_ty,
            body,
        })
    }

    fn parse_stmts_until_rbrace(&mut self) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        while !matches!(self.peek(), Some(Token::RBrace) | None) {
            stmts.push(self.parse_stmt()?);
        }
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        if matches!(self.peek(), Some(Token::Return)) {
            self.bump();
            let e = self.parse_expr()?;
            return Ok(Stmt::Return(e));
        }
        // Instance shorthand: `Ident : <expr>`
        if let Some(Token::Ident(_)) = self.peek() {
            if matches!(self.peek_at(1), Some(Token::Colon)) {
                let name = self.parse_ident()?;
                self.expect(&Token::Colon)?;
                let value = self.parse_expr()?;
                return Ok(Stmt::Instance(InstanceDecl { name, value }));
            }
            // Assignment: `Ident(.field)* = expr`
            if self.lookahead_is_assignment() {
                let root = self.parse_ident()?;
                let mut path = Vec::new();
                while matches!(self.peek(), Some(Token::Dot)) {
                    self.bump();
                    path.push(self.parse_ident()?);
                }
                self.expect(&Token::Eq)?;
                let value = self.parse_expr()?;
                return Ok(Stmt::Assign(AssignStmt { root, path, value }));
            }
        }
        let e = self.parse_expr()?;
        Ok(Stmt::Expr(e))
    }

    /// Look ahead for `Ident (`.` Ident)* =`. Caller has already verified Token::Ident is at pos.
    fn lookahead_is_assignment(&self) -> bool {
        let mut i = self.pos;
        if !matches!(self.toks.get(i).map(|s| &s.tok), Some(Token::Ident(_))) {
            return false;
        }
        i += 1;
        loop {
            match self.toks.get(i).map(|s| &s.tok) {
                Some(Token::Dot) => {
                    i += 1;
                    if !matches!(self.toks.get(i).map(|s| &s.tok), Some(Token::Ident(_))) {
                        return false;
                    }
                    i += 1;
                }
                Some(Token::Eq) => return true,
                _ => return false,
            }
        }
    }

    fn parse_instance_decl(&mut self) -> Result<InstanceDecl, String> {
        // top-level: Ident ( ':' expr | '{' fields '}' | '[' elems ']' )
        let name = self.parse_ident()?;
        match self.peek() {
            Some(Token::Colon) => {
                self.bump();
                let value = self.parse_expr()?;
                Ok(InstanceDecl { name, value })
            }
            Some(Token::LBrace) => {
                // node literal value bound to this name
                let lit = self.parse_node_literal(None)?;
                Ok(InstanceDecl { name, value: lit })
            }
            Some(Token::LBracket) => {
                let lit = self.parse_list_literal(None)?;
                Ok(InstanceDecl { name, value: lit })
            }
            other => Err(format!(
                "expected `:`, `{{`, or `[` after instance name, got {:?}",
                other
            )),
        }
    }

    fn parse_type(&mut self) -> Result<TypeRef, String> {
        match self.peek() {
            Some(Token::Ident(s)) => {
                // Built-in primitive wrapper names resolve to TypeRef::Primitive
                // when used in a type position; everything else becomes a Named ref
                // for the typechecker to look up.
                let name = s.clone();
                self.bump();
                let prim = match name.as_str() {
                    "Integer" => Some(Primitive::Integer),
                    "Float" => Some(Primitive::Float),
                    "Bool" => Some(Primitive::Bool),
                    "String" => Some(Primitive::String),
                    _ => None,
                };
                Ok(match prim {
                    Some(p) => TypeRef::Primitive(p),
                    None => TypeRef::Named(name),
                })
            }
            Some(Token::Node) => {
                // anonymous node: `node { f: T, ... }`
                self.bump();
                self.expect(&Token::LBrace)?;
                let mut fields = Vec::new();
                while !matches!(self.peek(), Some(Token::RBrace) | None) {
                    let fname = self.parse_ident()?;
                    self.expect(&Token::Colon)?;
                    let fty = self.parse_type()?;
                    fields.push(FieldDecl {
                        name: fname,
                        ty: fty,
                    });
                    if matches!(self.peek(), Some(Token::Comma)) {
                        self.bump();
                    } else {
                        break;
                    }
                }
                self.expect(&Token::RBrace)?;
                Ok(TypeRef::AnonNode(fields))
            }
            other => Err(format!("expected type, got {:?}", other)),
        }
    }

    fn parse_ident(&mut self) -> Result<String, String> {
        match self.peek().cloned() {
            Some(Token::Ident(s)) => {
                self.bump();
                Ok(s)
            }
            other => Err(format!("expected identifier, got {:?}", other)),
        }
    }

    fn parse_ident_or_anon(&mut self) -> Result<String, String> {
        match self.peek().cloned() {
            Some(Token::Ident(s)) => {
                self.bump();
                Ok(s)
            }
            Some(Token::Underscore3) => {
                self.bump();
                Ok(format!("__anon_{}", self.pos))
            }
            other => Err(format!("expected identifier or `___`, got {:?}", other)),
        }
    }

    // Pratt-ish expression parsing
    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_compare()
    }

    fn parse_compare(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek() {
                Some(Token::EqEq) => BinOp::Eq,
                Some(Token::NotEq) => BinOp::Neq,
                Some(Token::Lt) => BinOp::Lt,
                Some(Token::Lte) => BinOp::Lte,
                Some(Token::Gt) => BinOp::Gt,
                Some(Token::Gte) => BinOp::Gte,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_add()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Some(Token::Plus) => BinOp::Add,
                Some(Token::Minus) => BinOp::Sub,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_mul()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_postfix()?;
        loop {
            let op = match self.peek() {
                Some(Token::Star) => BinOp::Mul,
                Some(Token::Slash) => BinOp::Div,
                _ => break,
            };
            self.bump();
            let rhs = self.parse_postfix()?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut e = self.parse_primary()?;
        loop {
            match self.peek() {
                Some(Token::Dot) => {
                    self.bump();
                    let f = self.parse_ident()?;
                    e = Expr::Field(Box::new(e), f);
                }
                _ => break,
            }
        }
        Ok(e)
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.peek().cloned() {
            Some(Token::IntLit(n)) => {
                self.bump();
                Ok(Expr::IntLit(n))
            }
            Some(Token::FloatLit(f)) => {
                self.bump();
                Ok(Expr::FloatLit(f))
            }
            Some(Token::True) => {
                self.bump();
                Ok(Expr::BoolLit(true))
            }
            Some(Token::False) => {
                self.bump();
                Ok(Expr::BoolLit(false))
            }
            Some(Token::StringLit(s)) => {
                self.bump();
                Ok(Expr::StringLit(s))
            }
            Some(Token::LParen) => {
                self.bump();
                let e = self.parse_expr()?;
                self.expect(&Token::RParen)?;
                Ok(e)
            }
            Some(Token::If) => {
                self.bump();
                let cond = self.parse_expr()?;
                self.expect(&Token::LBrace)?;
                let then_branch = self.parse_stmts_until_rbrace()?;
                self.expect(&Token::RBrace)?;
                let else_branch = if matches!(self.peek(), Some(Token::Else)) {
                    self.bump();
                    self.expect(&Token::LBrace)?;
                    let s = self.parse_stmts_until_rbrace()?;
                    self.expect(&Token::RBrace)?;
                    Some(s)
                } else {
                    None
                };
                Ok(Expr::If {
                    cond: Box::new(cond),
                    then_branch,
                    else_branch,
                })
            }
            Some(Token::Ident(name)) => {
                self.bump();
                match self.peek() {
                    Some(Token::LParen) => {
                        // call
                        self.bump();
                        let mut args = Vec::new();
                        while !matches!(self.peek(), Some(Token::RParen) | None) {
                            args.push(self.parse_expr()?);
                            if matches!(self.peek(), Some(Token::Comma)) {
                                self.bump();
                            } else {
                                break;
                            }
                        }
                        self.expect(&Token::RParen)?;
                        Ok(Expr::Call(name, args))
                    }
                    Some(Token::LBrace) => self.parse_node_literal(Some(name)),
                    Some(Token::LBracket) => self.parse_list_literal(Some(name)),
                    _ => Ok(Expr::Ident(name)),
                }
            }
            other => Err(format!("expected expression, got {:?}", other)),
        }
    }

    fn parse_node_literal(&mut self, type_name: Option<String>) -> Result<Expr, String> {
        self.expect(&Token::LBrace)?;

        // Positional shorthand: if the body is a single bare expression (i.e. NOT
        // `Ident :`), treat it as the value of the lone `value` field. The
        // typechecker will reject this for nodes that don't have exactly one field.
        // Empty `{}` is still a valid (zero-field) node literal.
        let is_labeled = matches!(self.peek(), Some(Token::Ident(_)))
            && matches!(self.peek_at(1), Some(Token::Colon));
        if !is_labeled && !matches!(self.peek(), Some(Token::RBrace)) {
            let val = self.parse_expr()?;
            self.expect(&Token::RBrace)?;
            return Ok(Expr::NodeLiteral {
                type_name,
                fields: vec![("__positional".into(), val)],
            });
        }

        let mut fields = Vec::new();
        while !matches!(self.peek(), Some(Token::RBrace) | None) {
            let fname = self.parse_ident()?;
            self.expect(&Token::Colon)?;
            let fval = self.parse_expr()?;
            fields.push((fname, fval));
            if matches!(self.peek(), Some(Token::Comma)) {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(&Token::RBrace)?;
        Ok(Expr::NodeLiteral { type_name, fields })
    }

    fn parse_list_literal(&mut self, type_name: Option<String>) -> Result<Expr, String> {
        self.expect(&Token::LBracket)?;
        let mut elements = Vec::new();
        while !matches!(self.peek(), Some(Token::RBracket) | None) {
            elements.push(self.parse_expr()?);
            if matches!(self.peek(), Some(Token::Comma)) {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(&Token::RBracket)?;
        Ok(Expr::ListLiteral {
            type_name,
            elements,
        })
    }
}

pub fn parse(toks: &[TokSpan]) -> Result<Program, String> {
    let mut p = Parser::new(toks);
    p.parse_program()
}
