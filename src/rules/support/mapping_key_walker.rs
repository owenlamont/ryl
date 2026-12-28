/// Tracks key and value positions through a document's node events. Every document closes
/// what it opens, so nothing carries over to the next.
pub(crate) struct Walker<T, M = ()> {
    containers: Vec<Container<T, M>>,
}

struct Container<T, M> {
    in_key: bool,
    metadata: M,
    mapping: Option<MappingState<T>>,
}

struct MappingState<T> {
    expect_key: bool,
    payload: T,
}

impl<T, M> Walker<T, M> {
    pub(crate) const fn new() -> Self {
        Self {
            containers: Vec::new(),
        }
    }

    pub(crate) fn enter_mapping(&mut self, payload: T, metadata: M) {
        self.enter(
            metadata,
            Some(MappingState {
                expect_key: true,
                payload,
            }),
        );
    }

    pub(crate) fn enter_sequence(&mut self, metadata: M) {
        self.enter(metadata, None);
    }

    fn enter(&mut self, metadata: M, mapping: Option<MappingState<T>>) {
        let in_key = self.node().active();
        self.containers.push(Container {
            in_key,
            metadata,
            mapping,
        });
    }

    pub(crate) fn exit_container(&mut self) {
        self.containers.pop();
    }

    /// Advances past the next scalar, alias or collection. Every node must be counted:
    /// a skipped one would swap the keys and values after it.
    pub(crate) fn node(&mut self) -> NodeContext {
        let Some(parent) = self.containers.last_mut() else {
            return NodeContext {
                active: false,
                key_root: false,
            };
        };
        let key_root = parent.mapping.as_mut().is_some_and(|mapping| {
            let is_key = mapping.expect_key;
            mapping.expect_key = !is_key;
            is_key
        });
        NodeContext {
            active: key_root || parent.in_key,
            key_root,
        }
    }

    pub(crate) fn expects_key(&self) -> bool {
        self.containers
            .last()
            .and_then(|container| container.mapping.as_ref())
            .is_some_and(|mapping| mapping.expect_key)
    }

    pub(crate) fn current_mapping_mut(&mut self) -> Option<&mut T> {
        self.containers
            .last_mut()
            .and_then(|container| container.mapping.as_mut())
            .map(|mapping| &mut mapping.payload)
    }

    pub(crate) fn current_metadata_mut(&mut self) -> Option<&mut M> {
        self.containers
            .last_mut()
            .map(|container| &mut container.metadata)
    }

    pub(crate) fn any_metadata(&self, mut predicate: impl FnMut(&M) -> bool) -> bool {
        self.containers
            .iter()
            .any(|container| predicate(&container.metadata))
    }
}

#[derive(Copy, Clone)]
pub(crate) struct NodeContext {
    active: bool,
    key_root: bool,
}

impl NodeContext {
    pub(crate) const fn active(self) -> bool {
        self.active
    }

    pub(crate) const fn key_root(self) -> bool {
        self.key_root
    }
}
