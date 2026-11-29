// The node header (`tsrs_core::packed::LinkHeader<Node, Kind, NodeDataTag>`): every kind, a range of data tags and
// both flags round-trip with and without a parent, in both header forms (`FieldHeader`, used with compressed handles,
// and `WordHeader`, used with plain pointers), whatever the build. Also run under Miri (compressed handles in the Miri test base):
//   cargo miri test -p tsrs_ast --test integration node_header_test::
use tsrs_ast::generated::NodeDataTag;
use tsrs_ast::*;
use tsrs_core::packed::{FieldHeader, HeaderFlag, LinkHeader, WordHeader};

const TAGS: [NodeDataTag; 6] = [
    NodeDataTag::Token,
    NodeDataTag::Identifier,
    NodeDataTag::CallExpression,
    NodeDataTag::SourceFile,
    NodeDataTag::FlowSwitchClauseData,
    NodeDataTag::FlowReduceLabelData,
];

#[test]
fn header_fields_round_trip() {
    let f = NodeFactory::default();
    let parent = f.new_identifier("p");
    let kinds = if cfg!(miri) { 40 } else { Kind::Count as i16 + 1 };
    for k in 0..kinds {
        let kind = Kind::from_i16(k);
        for tag in TAGS {
            for flag_a in [false, true] {
                check(
                    &FieldHeader::<Node, Kind, NodeDataTag>::new(kind, tag, flag_a),
                    kind,
                    tag,
                    flag_a,
                    parent,
                );
                check(
                    &WordHeader::<Node, Kind, NodeDataTag>::new(kind, tag, flag_a),
                    kind,
                    tag,
                    flag_a,
                    parent,
                );
            }
        }
    }
}

#[test]
fn nodes_keep_kind_tag_parent_and_rare_tail() {
    let f = NodeFactory::default();
    let callee = f.new_identifier("callee");
    let arg = f.new_identifier("arg");
    let args = f.new_node_list(vec![arg]);
    let plain_call = f.new_call_expression(callee, None, None, args, NodeFlags::None);
    let targ = f.new_keyword_type_node(Kind::NumberKeyword);
    let type_args = f.new_node_list(vec![targ]);
    let rare_call = f.new_call_expression(callee, None, Some(type_args), args, NodeFlags::None);
    let comma = f.new_token(Kind::CommaToken);

    assert_eq!(plain_call.kind(), Kind::CallExpression);
    assert_eq!(rare_call.kind(), Kind::CallExpression);
    assert_eq!(plain_call.data_tag(), NodeDataTag::CallExpression);
    assert_eq!(callee.data_tag(), NodeDataTag::Identifier);
    assert_eq!(comma.kind(), Kind::CommaToken);
    // The rare tail is there only when a rare field was set, and reads back through the payload.
    assert!(plain_call.as_call_expression().type_arguments().is_none());
    assert_eq!(rare_call.as_call_expression().type_arguments(), Some(type_args));
    assert_eq!(rare_call.as_call_expression().expression, callee);
    assert_eq!(callee.as_identifier().text(), "callee");

    for n in [callee, arg, targ, comma] {
        assert!(n.parent().is_none() && !n.has_trailing_comma_marker());
    }
    arg.set_parent(Some(rare_call));
    targ.set_parent(Some(rare_call));
    arg.mark_trailing_comma();
    assert_eq!(arg.parent(), Some(rare_call));
    assert_eq!(targ.parent().map(|p| p.kind()), Some(Kind::CallExpression));
    assert!(arg.has_trailing_comma_marker() && !targ.has_trailing_comma_marker());
    assert_eq!(arg.kind(), Kind::Identifier);
    assert_eq!(arg.as_identifier().text(), "arg");
}

/// The header operations both forms share, so one check covers `FieldHeader` and `WordHeader`.
trait Header {
    fn k(&self) -> Kind;
    fn d(&self) -> NodeDataTag;
    fn has(&self, flag: HeaderFlag) -> bool;
    fn link(&self) -> Option<tsrs_core::P<Node>>;
    fn set_link(&self, link: Option<tsrs_core::P<Node>>);
    fn mark(&self);
}

macro_rules! header {
    ($t:ty) => {
        impl Header for $t {
            fn k(&self) -> Kind {
                <$t>::k(self)
            }
            fn d(&self) -> NodeDataTag {
                <$t>::d(self)
            }
            fn has(&self, flag: HeaderFlag) -> bool {
                <$t>::has(self, flag)
            }
            fn link(&self) -> Option<tsrs_core::P<Node>> {
                <$t>::link(self)
            }
            fn set_link(&self, link: Option<tsrs_core::P<Node>>) {
                <$t>::set_link(self, link)
            }
            fn mark(&self) {
                <$t>::mark(self)
            }
        }
    };
}
header!(FieldHeader<Node, Kind, NodeDataTag>);
header!(WordHeader<Node, Kind, NodeDataTag>);

fn check(h: &impl Header, kind: Kind, tag: NodeDataTag, flag_a: bool, parent: tsrs_core::P<Node>) {
    assert!(h.k() == kind && h.d() == tag && h.has(HeaderFlag::A) == flag_a);
    assert!(h.link().is_none() && !h.has(HeaderFlag::B));
    h.set_link(Some(parent));
    h.mark();
    assert!(h.k() == kind && h.d() == tag && h.has(HeaderFlag::A) == flag_a);
    assert!(h.link() == Some(parent) && h.has(HeaderFlag::B));
    h.set_link(None);
    assert!(h.link().is_none() && h.k() == kind && h.has(HeaderFlag::B));
}

#[test]
fn node_uses_the_build_s_header_form() {
    assert_eq!(std::mem::size_of::<LinkHeader<Node, Kind, NodeDataTag>>(), 8);
}
