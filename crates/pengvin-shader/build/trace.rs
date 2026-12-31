use std::collections::{HashMap, HashSet};
use std::ops::Range;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Block, Expr, Item, Signature, UseTree};

fn literal(expr: &Expr) -> bool {
    match expr {
        Expr::Lit(_) => true,
        Expr::Paren(e) => literal(&e.expr),
        Expr::Binary(e) => literal(&e.left) && literal(&e.right),
        Expr::Unary(e) => literal(&e.expr),
        _ => false,
    }
}

fn module(name: &str) -> &str {
    name.strip_suffix("/mod.rs")
        .or_else(|| name.strip_suffix(".rs"))
        .unwrap()
}

fn imported(base: &str, tree: &UseTree) -> Option<Vec<(String, String)>> {
    match tree {
        UseTree::Path(path) => {
            let base = match path.ident.to_string().as_str() {
                "crate" => String::new(),
                "self" => base.to_owned(),
                "super" => base.rsplit_once('/').map_or("", |p| p.0).to_owned(),
                name if base.is_empty() => name.to_owned(),
                name => format!("{base}/{name}"),
            };
            imported(&base, &path.tree)
        }
        UseTree::Name(n) if n.ident != "self" => {
            Some(vec![(n.ident.to_string(), format!("{base}/{}", n.ident))])
        }
        UseTree::Group(g) => {
            let mut names = Vec::new();
            for item in &g.items {
                names.extend(imported(base, item)?);
            }
            Some(names)
        }
        _ => None,
    }
}

#[derive(Default)]
pub struct Program {
    types: HashSet<String>,
    exports: HashMap<String, String>,
    declarations: HashMap<String, blake3::Hasher>,
    shared: Vec<String>,
    units: Vec<(blake3::Hash, String)>,
}

pub struct ParsedFile {
    types: Vec<String>,
    exports: Vec<(String, String)>,
    top_items: Vec<TopItem>,
}

enum TopItem {
    Use {
        range: Range<usize>,
        names: Vec<(String, String)>,
    },
    FnOrConst(Scope),
    Impl(Vec<Scope>),
    Other(Vec<Scope>),
}

pub struct PreparedFile {
    name: String,
    declarations: Vec<(String, blake3::Hash)>,
    units: Vec<(usize, blake3::Hash, String)>,
    shape: String,
    raw: String,
}

fn qualify(bindings: &HashMap<String, String>, fragment: &str) -> String {
    let code = super::source::code(fragment);
    if bindings.is_empty() {
        return code;
    }
    let mut qualified = code.clone();
    for word in code.split(|c: char| !c.is_alphanumeric() && c != '_') {
        if let Some(path) = bindings.get(word) {
            qualified.push('\0');
            qualified.push_str(path);
        }
    }
    qualified
}

pub fn parse_file(name: &str, text: &str) -> ParsedFile {
    let file = syn::parse_file(text).unwrap_or_else(|error| panic!("{name}: {error}"));
    let base = module(name);
    let mut types = Vec::new();
    let mut exports = Vec::new();
    for item in &file.items {
        let (ident, attrs) = match item {
            Item::Struct(t) => (&t.ident, &t.attrs),
            Item::Enum(t) => (&t.ident, &t.attrs),
            Item::Use(u)
                if u.attrs.is_empty()
                    && u.leading_colon.is_none()
                    && !matches!(u.vis, syn::Visibility::Inherited) =>
            {
                for (n, path) in imported(base, &u.tree).unwrap_or_default() {
                    exports.push((format!("{base}/{n}"), path));
                }
                continue;
            }
            _ => continue,
        };
        if !attrs
            .iter()
            .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
        {
            types.push(format!("{base}/{ident}"));
        }
    }

    let leaf = !file
        .items
        .iter()
        .any(|item| matches!(item, Item::Mod(_) | Item::Macro(_)));
    let mut top_items = Vec::new();
    for item in &file.items {
        match item {
            Item::Use(import)
                if leaf
                    && matches!(import.vis, syn::Visibility::Inherited)
                    && import.attrs.is_empty()
                    && import.leading_colon.is_none() =>
            {
                if let Some(names) = imported(base, &import.tree) {
                    top_items.push(TopItem::Use {
                        range: import.span().byte_range(),
                        names,
                    });
                    continue;
                }
                let mut tmp = Scope::default();
                tmp.visit_item(item);
                top_items.push(TopItem::Other(tmp.children));
            }
            Item::Fn(fun) if fun.sig.constness.is_none() => {
                let mut tmp = Scope::default();
                tmp.named(0, fun.span(), &fun.sig, &fun.block);
                for child in tmp.children {
                    top_items.push(TopItem::FnOrConst(child));
                }
            }
            Item::Const(value) if literal(&value.expr) => {
                top_items.push(TopItem::FnOrConst(Scope {
                    range: value.span().byte_range(),
                    symbol: Some((0, value.ident.to_string())),
                    ..Default::default()
                }));
            }
            Item::Impl(group) if group.trait_.is_none() => {
                let mut tmp = Scope::default();
                for member in &group.items {
                    match member {
                        syn::ImplItem::Fn(fun) if fun.sig.constness.is_none() => {
                            tmp.named(1, fun.span(), &fun.sig, &fun.block);
                        }
                        _ => tmp.visit_impl_item(member),
                    }
                }
                top_items.push(TopItem::Impl(tmp.children));
            }
            _ => {
                let mut tmp = Scope::default();
                tmp.visit_item(item);
                top_items.push(TopItem::Other(tmp.children));
            }
        }
    }

    ParsedFile {
        types,
        exports,
        top_items,
    }
}

impl Program {
    pub fn register(&mut self, parsed: &ParsedFile) {
        self.types.extend(parsed.types.iter().cloned());
        self.exports.extend(parsed.exports.iter().cloned());
    }

    pub fn prepare(&self, name: &str, parsed: ParsedFile, text: &str, raw: String) -> PreparedFile {
        let mut bindings = HashMap::new();
        let mut scope = Scope {
            range: 0..text.len(),
            ..Default::default()
        };
        let mut owner = 0;
        for item in parsed.top_items {
            match item {
                TopItem::Use { range, names } => {
                    if names
                        .iter()
                        .all(|(_, p)| self.types.contains(self.exports.get(p).unwrap_or(p)))
                    {
                        bindings.extend(names);
                        scope.children.push(Scope {
                            range,
                            ..Default::default()
                        });
                        continue;
                    }
                }
                TopItem::FnOrConst(child) => {
                    scope.children.push(child);
                    continue;
                }
                TopItem::Impl(mut children) => {
                    for child in &mut children {
                        if let Some((slot, _)) = &mut child.symbol {
                            *slot = owner + 1;
                        }
                    }
                    scope.children.extend(children);
                }
                TopItem::Other(children) => scope.children.extend(children),
            }
            owner += 1;
        }
        let mut declarations = Vec::new();
        let mut units = Vec::new();
        scope.collect(
            blake3::hash(name.as_bytes()),
            text,
            &bindings,
            &mut declarations,
            &mut units,
        );
        let shape = qualify(&bindings, &scope.shape(text));
        PreparedFile {
            name: name.to_owned(),
            declarations,
            units,
            shape,
            raw,
        }
    }

    pub fn apply(&mut self, mut prepared: PreparedFile) -> String {
        for (name, id) in prepared.declarations {
            self.declarations
                .entry(name)
                .or_default()
                .update(id.as_bytes());
        }
        let mut inserts = Vec::with_capacity(prepared.units.len());
        for (pos, id, code) in prepared.units {
            inserts.push((pos, self.units.len()));
            self.units.push((id, code));
        }
        for (pos, index) in inserts.into_iter().rev() {
            prepared
                .raw
                .insert_str(pos, &format!("crate::dependencies::record({index});"));
        }
        self.shared.push(prepared.name);
        self.shared.push(prepared.shape);
        prepared.raw
    }

    pub fn whole(&mut self, name: &str, code: String) -> usize {
        self.units.push((blake3::hash(name.as_bytes()), code));
        self.units.len() - 1
    }

    fn fingerprint(&self, state: &mut blake3::Hasher, code: &str) {
        state.update(blake3::hash(code.as_bytes()).as_bytes());
        for word in code.split(|c: char| !c.is_alphanumeric() && c != '_') {
            if let Some(declaration) = self.declarations.get(word) {
                state.update(declaration.finalize().as_bytes());
            }
        }
    }

    pub fn finish(&self, common: &mut blake3::Hasher) -> Vec<[u8; 32]> {
        for shared in &self.shared {
            self.fingerprint(common, shared);
        }
        if self.units.is_empty() {
            return Vec::new();
        }
        let workers = std::env::var("NUM_JOBS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or_else(|| std::thread::available_parallelism().map(usize::from).unwrap_or(1))
            .clamp(1, self.units.len());
        let chunk = self.units.len().div_ceil(workers).max(1);
        std::thread::scope(|scope| {
            let handles: Vec<_> = self
                .units
                .chunks(chunk)
                .map(|slice| {
                    scope.spawn(move || {
                        slice
                            .iter()
                            .map(|(id, code)| {
                                let mut h = blake3::Hasher::new_keyed(id.as_bytes());
                                self.fingerprint(&mut h, code);
                                *h.finalize().as_bytes()
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            let mut out = Vec::with_capacity(self.units.len());
            for h in handles {
                out.extend(h.join().unwrap());
            }
            out
        })
    }
}

#[derive(Default)]
struct Scope {
    range: Range<usize>,
    body: Option<usize>,
    symbol: Option<(usize, String)>,
    children: Vec<Scope>,
}

impl Scope {
    fn named(&mut self, owner: usize, span: proc_macro2::Span, sig: &Signature, block: &Block) {
        let child = self.track(block);
        child.range.start = span.byte_range().start;
        child.symbol = Some((owner, sig.ident.to_string()));
    }

    fn track(&mut self, block: &Block) -> &mut Scope {
        let range = block.brace_token.span.join().byte_range();
        let mut child = Self {
            body: Some(range.start),
            range,
            ..Default::default()
        };
        child.visit_block(block);
        self.children.push(child);
        self.children.last_mut().unwrap()
    }

    fn shape(&self, text: &str) -> String {
        let mut masked = String::new();
        let mut start = self.range.start;
        for child in &self.children {
            masked.push_str(&text[start..child.range.start]);
            masked.push_str(if child.symbol.is_some() || child.body.is_none() {
                " "
            } else {
                "{__tracked}"
            });
            start = child.range.end;
        }
        masked.push_str(&text[start..self.range.end]);
        masked
    }

    fn collect(
        &self,
        parent: blake3::Hash,
        text: &str,
        bindings: &HashMap<String, String>,
        declarations: &mut Vec<(String, blake3::Hash)>,
        units: &mut Vec<(usize, blake3::Hash, String)>,
    ) {
        let mut position = 0u64;
        for child in &self.children {
            let id = match &child.symbol {
                Some((owner, name)) => {
                    let end = child.body.unwrap_or(child.range.end);
                    let header = qualify(bindings, &text[child.range.start..end]);
                    let mut id = blake3::Hasher::new_keyed(parent.as_bytes());
                    id.update(&(*owner as u64).to_le_bytes())
                        .update(header.as_bytes());
                    let id = id.finalize();
                    declarations.push((name.clone(), id));
                    id
                }
                None if child.body.is_none() => continue,
                None => {
                    position += 1;
                    blake3::keyed_hash(parent.as_bytes(), &position.to_le_bytes())
                }
            };
            let Some(body) = child.body else { continue };
            let code = qualify(bindings, &child.shape(text));
            units.push((body + 1, id, code));
            child.collect(id, text, bindings, declarations, units);
        }
    }
}

impl<'a> Visit<'a> for Scope {
    fn visit_item_fn(&mut self, fun: &'a syn::ItemFn) {
        if fun.sig.constness.is_none() {
            self.track(&fun.block);
        }
    }

    fn visit_impl_item_fn(&mut self, fun: &'a syn::ImplItemFn) {
        if fun.sig.constness.is_none() {
            self.track(&fun.block);
        }
    }

    fn visit_trait_item_fn(&mut self, fun: &'a syn::TraitItemFn) {
        if let Some(body) = &fun.default {
            self.track(body);
        }
    }

    fn visit_expr_if(&mut self, branch: &'a syn::ExprIf) {
        self.visit_expr(&branch.cond);
        self.track(&branch.then_branch);
        if let Some((_, other)) = &branch.else_branch {
            if let Expr::Block(body) = &**other {
                self.track(&body.block);
            } else {
                self.visit_expr(other);
            }
        }
    }

    fn visit_arm(&mut self, arm: &'a syn::Arm) {
        if let Expr::Block(body) = &*arm.body {
            self.track(&body.block);
        } else {
            visit::visit_arm(self, arm);
        }
    }

    fn visit_expr_const(&mut self, _: &'a syn::ExprConst) {}
    fn visit_item_const(&mut self, _: &'a syn::ItemConst) {}
    fn visit_impl_item_const(&mut self, _: &'a syn::ImplItemConst) {}
    fn visit_item_static(&mut self, _: &'a syn::ItemStatic) {}
    fn visit_type(&mut self, _: &'a syn::Type) {}
    fn visit_generic_argument(&mut self, _: &'a syn::GenericArgument) {}
}
