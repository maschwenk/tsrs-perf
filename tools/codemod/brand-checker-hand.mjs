// Hand fixes after the branding codemod (tools/codemod/brand-checker.mjs): the few places where a rule would be
// longer than the fix. Each fix names what it replaces; a fix that no longer applies (newer upstream code) fails
// loudly so it can be redone by hand. Usage: node brand-checker-hand.mjs <crates/tsrs_checker/src>
import fs from "node:fs";
import path from "node:path";

const src = process.argv[2];
const fixes = [
    // A type comparer is allocated like any closure the checker keeps: in the current target (P::new's arena),
    // for the checker's lifetime (core `alloc` is for 'static values only).
    ["types.rs", /(fn type_comparer<'c>\([\s\S]*?\)\s*->\s*TypeComparerIn<'c>\s*\{\s*)alloc\(f\)/, "$1Ptr::new_current(f).get()"],
    // A scope guard that captures the node builder lives as long as the builder.
    ["nodebuilderimpl_2.rs", /struct Defer\(Box<dyn FnMut\(\)>\);/, "struct Defer<'c>(Box<dyn FnMut() + 'c>);"],
    ["nodebuilderimpl_2.rs", /impl Drop for Defer \{/, "impl Drop for Defer<'_> {"],
    // A parameter list read from branded signatures.
    ["nodecopy.rs", /let mut params: &'static \[P<Symbol>\] = &\[\];/, "let mut params: &'c [P<Symbol>] = &[];"],
    // Type's packed word holds an AST Symbol ('static) or a checker TypeSymbolAlias ('c).
    ["types.rs", /type TypeSymbolWordIn<'c> = PEitherIn<'c, Symbol, TypeSymbolAliasIn<'c>>;/, "type TypeSymbolWordIn<'c> = PEitherIn<'static, 'c, Symbol, TypeSymbolAliasIn<'c>>;"],
    // Export symbol tables are AST values (P<SymbolTable>), allocated in the process arena.
    ["checker_08.rs", /\(self\.cx\.alloc\(exports\), type_only_export_star_map\)/, "(P::new(exports), type_only_export_star_map)"],
    // Closure takes `&ExclusiveCx<'c>` at call time instead of calling `'static` LinkStore::get.
    [
        "emitresolver.rs",
        /fn noop_add_visible_alias\(declaration: P<Node>, aliasing_statement: P<Node>\) \{/,
        "fn noop_add_visible_alias(_cx: &ExclusiveCx<'_>, declaration: P<Node>, aliasing_statement: P<Node>) {",
    ],
    [
        "emitresolver.rs",
        /let mut add_visible_alias: Box<dyn FnMut\(P<Node>, P<Node>\) \+ '_> =\s*if should_compute_alias_to_make_visible \{\s*let aliases_to_make_visible_set = &mut aliases_to_make_visible_set;\s*Box::new\(move \|declaration: P<Node>, aliasing_statement: P<Node>\| \{\s*self\.links\s*\.declaration_links\s*\.get\(declaration\)/,
        "let mut add_visible_alias: Box<dyn FnMut(&ExclusiveCx<'c>, P<Node>, P<Node>) + '_> =\n                if should_compute_alias_to_make_visible {\n                    let aliases_to_make_visible_set = &mut aliases_to_make_visible_set;\n                    Box::new(move |cx: &ExclusiveCx<'c>, declaration: P<Node>, aliasing_statement: P<Node>| {\n                        self.links\n                            .declaration_links\n                            .get_in(cx, declaration)",
    ],
    [
        "emitresolver.rs",
        /\badd_visible_alias\(/g,
        "add_visible_alias(&c.cx, ",
    ],
    // SyntheticExpression stores a `'static` index into CheckerIn::synthetic_expression_types instead of `Ptr<'c, TypeIn<'c>>` behind `&'static dyn Any`.
    [
        "checker.rs",
        /(pub\(crate\) emit_resolver: Option<Ptr<'c, EmitResolverIn<'c>>>,)/,
        "$1\n    pub(crate) synthetic_expression_types: std::cell::RefCell<Vec<Ptr<'c, TypeIn<'c>>>>,",
    ],
    [
        "checker.rs",
        /(emit_resolver_links: cx\.alloc\(EmitResolverLinks::default\(\)\),\n\s*emit_resolver: None,\n\s*overlay: Box::default\(\),\n\s*seed_mode: false,\n\s*is_fork: false,)/,
        "emit_resolver_links: cx.alloc(EmitResolverLinks::default()),\n        emit_resolver: None,\n        synthetic_expression_types: std::cell::RefCell::new(Vec::new()),\n        overlay: Box::default(),\n        seed_mode: false,\n        is_fork: false,",
    ],
    [
        "checker.rs",
        /(emit_resolver_links: cx\.alloc\(EmitResolverLinks::default\(\)\),\n\s*emit_resolver: None,\n\s*overlay: Box::default\(\),\n\s*seed_mode: false,\n\s*is_fork: true,)/,
        "emit_resolver_links: cx.alloc(EmitResolverLinks::default()),\n            emit_resolver: None,\n            synthetic_expression_types: std::cell::RefCell::new(\n                base.synthetic_expression_types.borrow().clone(),\n            ),\n            overlay: Box::default(),\n            seed_mode: false,\n            is_fork: true,",
    ],
    [
        "checker_15.rs",
        /pub\(crate\) fn synthetic_expression_type<'c>\(node: P<Node>\) -> Ptr<'c, TypeIn<'c>> \{\s*\*node\s*\.as_synthetic_expression\(\)\s*\.type_\s*\.downcast_ref::<Ptr<'c, TypeIn<'c>>>\(\)\s*\.expect\("SyntheticExpression\.Type must hold a checker \*Type"\)\s*\}\s*impl<'c> CheckerIn<'c> \{\s*\/\/ checker\.go:30605\s*pub\(crate\) fn create_synthetic_expression\(\s*parent: P<Node>,\s*t: Ptr<'c, TypeIn<'c>>,\s*is_spread: bool,\s*tuple_name_source: Option<P<Node>>,\s*\) -> P<Node> \{\s*let result = tsrs_ast::NodeFactory::default\(\)\.new_synthetic_expression\(\s*alloc\(t\),\s*is_spread,\s*tuple_name_source,\s*\);/,
        `struct SyntheticTypeId(usize);

impl<'c> CheckerIn<'c> {
    pub(crate) fn synthetic_expression_type(&self, node: P<Node>) -> Ptr<'c, TypeIn<'c>> {
        let id = node
            .as_synthetic_expression()
            .type_
            .downcast_ref::<SyntheticTypeId>()
            .expect("SyntheticExpression.Type must hold a checker *Type");
        self.synthetic_expression_types.borrow()[id.0]
    }

    // checker.go:30605
    pub(crate) fn create_synthetic_expression(
        &self,
        parent: P<Node>,
        t: Ptr<'c, TypeIn<'c>>,
        is_spread: bool,
        tuple_name_source: Option<P<Node>>,
    ) -> P<Node> {
        let mut types = self.synthetic_expression_types.borrow_mut();
        let id = SyntheticTypeId(types.len());
        types.push(t);
        drop(types);
        let result = tsrs_ast::NodeFactory::default().new_synthetic_expression(
            alloc(id),
            is_spread,
            tuple_name_source,
        );`,
    ],
    ["checker_05.rs", /\bSelf::create_synthetic_expression\(/g, "self.create_synthetic_expression("],
    ["checker_06.rs", /\bSelf::create_synthetic_expression\(/g, "self.create_synthetic_expression("],
    ["checker_15.rs", /\bSelf::create_synthetic_expression\(/g, "self.create_synthetic_expression("],
    ["checker_06.rs", /\bsynthetic_expression_type\(node\)/, "self.synthetic_expression_type(node)"],
    ["checker_14.rs", /\bsynthetic_expression_type\(arg\)/g, "self.synthetic_expression_type(arg)"],
    // Lifetime-generic NodeVisitorIn<'c> for checker-capturing AST visitors.
    ["nodebuilder_types.rs", /use tsrs_ast::\{NodeFactory, VisitFn\};/, "use tsrs_ast::{NodeFactory, VisitFnIn};"],
    ["nodebuilder_types.rs", /pub\(crate\) clone_binding_name_visitor: OnceCell<VisitFn>,/, "pub(crate) clone_binding_name_visitor: OnceCell<VisitFnIn<'c>>,"],
    [
        "nodebuilderimpl_1.rs",
        /let visit: VisitFn = Rc::new\(move \|_v: &mut NodeVisitor, node: P<Node>\| \{/,
        "let visit: VisitFnIn<'c> = Rc::new(move |_v: &mut NodeVisitorIn<'c>, node: P<Node>| {",
    ],
    ["nodebuilderimpl_1.rs", /NodeVisitorHooks::default\(\)/, "NodeVisitorHooksIn::default()"],
    ["nodecopy.rs", /\bNodeVisitorHooks\b/g, "NodeVisitorHooksIn"],
    ["nodecopy.rs", /\bNodeVisitor\b/g, "NodeVisitorIn<'c>"],
    ["nodecopy.rs", /\bVisitFn\b/g, "VisitFnIn<'c>"],
    ["nodecopy.rs", /\bVisitNodeHook\b/g, "VisitNodeHookIn<'c>"],
    ["nodecopy.rs", /\bVisitNodesHook\b/g, "VisitNodesHookIn<'c>"],
    // Clippy hygiene: unused imports replaced by `In` forms, unused `_c` prefix, and non-branded fork lifetime.
    ["checker.rs", /use tsrs_core::PSliceCell;\n/, ""],
    [
        "links.rs",
        /(impl SymbolReferenceLinkStore \{\n\s*\/\/\/ Shared graph: a copy \(the slots are heap data of the frozen seed checker\)\.\n\s*#\[must_use\]\n\s*)pub\(crate\) fn fork\(&'_ self\) -> Self \{/,
        "$1pub(crate) fn fork(&self) -> Self {",
    ],
    ["types.rs", /use tsrs_core::packed::\{Either, Headed, PEither, RefEither\};/, "use tsrs_core::packed::{Either, Headed};"],
    ["types.rs", /use tsrs_core::sharedgraph::\{OvCell, OvExact, OvOptionThinSliceCell, RawWord\};/, "use tsrs_core::sharedgraph::{OvCell, OvExact, RawWord};"],
    ["types.rs", /use tsrs_core::\{OptionThinSliceCell, TextPos, ThinSliceCell\};/, "use tsrs_core::TextPos;"],
    [
        "emitresolver.rs",
        /(pub fn set_referenced_import_declaration\(\s*&self,\s*)_c: &mut (CheckerIn<'c>,\s*node: P<Node>,\s*ref_: P<Node>,\s*\)\s*\{\s*self\.links\.jsx_links\.get_in\(&)_c(\.cx, node\))/,
        "$1c: &$2c$3",
    ],
    // Checked handle conversion for branded arena values.
    ["checker.rs", /fn as_p\(&'c self\) -> Ptr<'c, InferenceContextIn<'c>> \{\s*P::from_static\(self\)/, "fn as_p(&'c self) -> Ptr<'c, InferenceContextIn<'c>> {\n        Ptr::from_ref(self)"],
    ["jsx.rs", /pub type InvalidTextDiagnosticFn = InvalidTextDiagnosticFnIn<'static>;\n/, ""],
    ["jsx.rs", /impl<'c> CheckerIn<'c> \{\n(\s*\/\/ jsx\.go:1449)/, "impl CheckerIn<'_> {\n$1"],
    ["flow.rs", /Self::each_type_contained_in\(regular_type, &switch_types\)/, "Self::each_type_contained_in(regular_type, switch_types)"],
];
let failed = 0;
for (const [file, from, to] of fixes) {
    const f = path.join(src, file);
    const t = fs.readFileSync(f, "utf8");
    if (!from.test(t)) { console.error(`hand fix no longer applies: ${file}: ${from}`); failed++; continue; }
    fs.writeFileSync(f, t.replace(from, to));
}
console.log(`${fixes.length - failed} of ${fixes.length} hand fixes applied`);
process.exit(failed ? 1 : 0);
