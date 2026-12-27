// Vendored from saphyr v0.0.6 (`saphyr/src/loader.rs`), specialized to `YamlOwned`
// and retargeted at ryl-yaml-parser's event stream. Saphyr is MIT OR Apache-2.0; ryl
// ships under MIT.

use std::borrow::Cow;
use std::collections::BTreeMap;

use ryl_yaml_parser::{
    Event, Marker, Parser, ScalarStyle, ScanError, Span, SpannedEventReceiver, Tag,
};

use super::{core_schema_suffix, is_core_schema};
use crate::yaml_dom::scalar::Scalar;
use crate::yaml_dom::yaml_owned::{MappingOwned, YamlOwned};

/// Cap on bytes the loader copies for anchors, aliases and tags, each of which can repeat
/// a few source bytes into many.
const MAX_COPIED_BYTES: usize = 4 * 1024 * 1024;

/// What one node costs a copy beyond its text, with room for collection overhead.
const NODE_BYTES: usize = 2 * size_of::<YamlOwned>();

/// # Errors
/// Propagates [`ScanError`] when the parser rejects the input, or when
/// its anchors, aliases and tags copy more than [`MAX_COPIED_BYTES`].
pub fn load_owned_documents(
    source: &str,
    resolve_plain: Option<fn(Cow<'_, str>) -> Option<Scalar<'_>>>,
) -> Result<Vec<YamlOwned>, ScanError> {
    let mut parser = Parser::new_from_str(source);
    let mut loader = Loader {
        resolve_plain,
        ..Loader::default()
    };
    parser.load(&mut loader, true)?;
    if let Some(mark) = loader.overflow {
        return Err(ScanError::new(
            mark,
            format!(
                "too many alias expansions (limit {MAX_COPIED_BYTES} bytes); \
                 refusing to expand further to avoid a denial-of-service"
            ),
        ));
    }
    Ok(loader.docs)
}

enum Container {
    Sequence(Vec<YamlOwned>),
    Mapping(MappingOwned, YamlOwned),
}

struct Frame {
    container: Container,
    anchor_id: usize,
    tag: Option<Tag>,
    /// Bytes a copy of the container costs so far.
    size: usize,
}

#[derive(Default)]
struct Loader {
    resolve_plain: Option<fn(Cow<'_, str>) -> Option<Scalar<'_>>>,
    docs: Vec<YamlOwned>,
    stack: Vec<Frame>,
    root: Option<YamlOwned>,
    /// Each anchor's value and the bytes a copy of it costs.
    anchors: BTreeMap<usize, (YamlOwned, usize)>,
    /// Running total against [`MAX_COPIED_BYTES`].
    copied: usize,
    /// First location where [`MAX_COPIED_BYTES`] was exceeded.
    overflow: Option<Marker>,
}

impl<'input> SpannedEventReceiver<'input> for Loader {
    fn on_event(&mut self, ev: Event<'input>, span: Span) {
        match ev {
            Event::DocumentEnd => {
                let node = self.root.take().unwrap_or(YamlOwned::BadValue);
                self.docs.push(node);
            }
            Event::SequenceStart(_, aid, tag) => {
                self.open_frame(Container::Sequence(Vec::new()), aid, tag, span);
            }
            Event::MappingStart(_, aid, tag) => {
                let mapping =
                    Container::Mapping(MappingOwned::new(), YamlOwned::BadValue);
                self.open_frame(mapping, aid, tag, span);
            }
            Event::MappingEnd | Event::SequenceEnd => {
                let frame = self
                    .stack
                    .pop()
                    .expect("structure end without matching start");
                let (node, size) = self.close_frame(frame, span.start);
                self.attach(node, size);
            }
            Event::Scalar(value, style, aid, tag) => {
                let mut size = NODE_BYTES + value.len();
                let scalar = if tag.is_none()
                    && style == ScalarStyle::Plain
                    && let Some(resolve) = self.resolve_plain
                {
                    resolve(value)
                } else {
                    Scalar::resolve_scalar(value, style, tag.as_ref())
                };
                let node = scalar.map_or(YamlOwned::BadValue, |scalar| {
                    YamlOwned::Value(scalar.into_owned())
                });
                let tag = tag.filter(|tag| !is_core_schema(tag));
                let node = match self.own_tag(tag, span.start) {
                    Some(tag) => {
                        size += tag_bytes(&tag);
                        YamlOwned::Tagged(tag, Box::new(node))
                    }
                    None => node,
                };
                self.store_anchor(aid, &node, size, span.start);
                self.attach(node, size);
            }
            Event::Alias(id) => {
                // the parser rejects unresolved aliases during the scan, but a linter
                // must not panic on malformed input, so fall back to `BadValue`.
                let size = self.anchors.get(&id).map_or(NODE_BYTES, |(_, size)| *size);
                let copied = self.charge(size, span.start);
                let anchor = self.anchors.get(&id).filter(|_| copied);
                let node = anchor.map_or(YamlOwned::BadValue, |(node, _)| node.clone());
                self.attach(node, size);
            }
            _ => {}
        }
    }
}

fn tag_bytes(tag: &Tag) -> usize {
    tag.handle().len() + tag.suffix().len() + tag.original_handle().len()
}

impl Loader {
    /// Count a copy before making it; once the total passes the cap, no later copy is made.
    fn charge(&mut self, bytes: usize, mark: Marker) -> bool {
        self.copied = self.copied.saturating_add(bytes);
        let allowed = self.copied <= MAX_COPIED_BYTES;
        if !allowed {
            self.overflow.get_or_insert(mark);
        }
        allowed
    }

    /// A `%TAG` prefix repeats in every tag that uses it, so tags are charged too.
    fn own_tag(&mut self, tag: Option<Cow<'_, Tag>>, mark: Marker) -> Option<Tag> {
        tag.filter(|tag| self.charge(tag_bytes(tag), mark))
            .map(Cow::into_owned)
    }

    fn store_anchor(&mut self, id: usize, node: &YamlOwned, size: usize, mark: Marker) {
        if id > 0 && self.charge(size, mark) {
            self.anchors.insert(id, (node.clone(), size));
        }
    }

    fn open_frame(
        &mut self,
        container: Container,
        anchor_id: usize,
        tag: Option<Cow<'_, Tag>>,
        span: Span,
    ) {
        let tag = self.own_tag(tag, span.start);
        self.stack.push(Frame {
            container,
            anchor_id,
            size: NODE_BYTES + tag.as_ref().map_or(0, tag_bytes),
            tag,
        });
    }

    fn close_frame(&mut self, frame: Frame, mark: Marker) -> (YamlOwned, usize) {
        let Frame {
            container,
            anchor_id,
            tag,
            size,
        } = frame;
        // `default_suffix` is the core tag this collection resolves to implicitly, so
        // an explicit tag equal to it is redundant and dropped.
        let (node, default_suffix) = match container {
            Container::Sequence(seq) => (YamlOwned::Sequence(seq), "seq"),
            Container::Mapping(map, _) => (YamlOwned::Mapping(map), "map"),
        };
        // Drop only the matching default core tag; a mismatched core tag (`!!seq` on a
        // mapping), unknown core suffix (`!!custom`), or local tag is kept as `Tagged`
        // so config validation rejects it rather than treating the node as untyped.
        let node = match tag {
            Some(tag)
                if core_schema_suffix(&tag).as_deref() == Some(default_suffix) =>
            {
                node
            }
            Some(tag) => YamlOwned::Tagged(tag, Box::new(node)),
            None => node,
        };
        self.store_anchor(anchor_id, &node, size, mark);
        (node, size)
    }

    fn attach(&mut self, node: YamlOwned, size: usize) {
        match self.stack.last_mut() {
            Some(frame) => {
                frame.size = frame.size.saturating_add(size);
                match &mut frame.container {
                    Container::Sequence(seq) => seq.push(node),
                    Container::Mapping(map, pending_key) => {
                        if matches!(pending_key, YamlOwned::BadValue) {
                            *pending_key = node;
                        } else {
                            let key =
                                std::mem::replace(pending_key, YamlOwned::BadValue);
                            map.insert(key, node);
                        }
                    }
                }
            }
            None => self.root = Some(node),
        }
    }
}
