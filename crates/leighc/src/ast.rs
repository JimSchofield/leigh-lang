use std::ops::Range;

pub type Span = Range<usize>;

#[derive(Debug, Clone, PartialEq)]
pub struct Spanned<T> {
    pub node: T,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Primitive {
    Integer,
    Float,
    Bool,
    String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeRef {
    Primitive(Primitive),
    Named(String),
    AnonNode(Vec<FieldDecl>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDecl {
    pub name: String,
    pub ty: TypeRef,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decl {
    Node(NodeDecl),
    List(ListDecl),
    Fn(FnDecl),
    Instance(InstanceDecl),
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeDecl {
    pub name: String,
    pub fields: Vec<FieldDecl>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListDecl {
    pub name: String,
    pub element: TypeRef,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnParam {
    pub fields: Vec<String>,
    pub ty: TypeRef,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnDecl {
    pub name: String,
    pub params: Vec<FnParam>,
    pub return_ty: Option<TypeRef>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InstanceDecl {
    pub name: String,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Expr(Expr),
    Instance(InstanceDecl),
    Return(Expr),
    Assign(AssignStmt),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AssignStmt {
    /// Target is `Ident` followed by zero or more `Field` accesses.
    /// Stored as a chain: `(root_ident, [field1, field2, ...])`.
    pub root: String,
    pub path: Vec<String>,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    IntLit(i64),
    FloatLit(f64),
    BoolLit(bool),
    StringLit(String),
    Ident(String),
    Field(Box<Expr>, String),
    Call(String, Vec<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    If {
        cond: Box<Expr>,
        then_branch: Vec<Stmt>,
        else_branch: Option<Vec<Stmt>>,
    },
    NodeLiteral {
        type_name: Option<String>,
        fields: Vec<(String, Expr)>,
    },
    ListLiteral {
        type_name: Option<String>,
        elements: Vec<Expr>,
    },
    /// Subscript: `expr[idx]`. Used for list indexing.
    Index(Box<Expr>, Box<Expr>),
    ShorthandValue(Box<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Program {
    pub decls: Vec<Decl>,
}
