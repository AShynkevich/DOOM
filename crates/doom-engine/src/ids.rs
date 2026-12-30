// SPDX-License-Identifier: GPL-2.0-only

//! Typed indices replacing the C pointer graph.

macro_rules! define_ids {
    ($($name:ident),* $(,)?) => {
        $(
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
            pub struct $name(pub usize);

            impl $name {
                #[inline]
                pub const fn index(self) -> usize {
                    self.0
                }
            }
        )*
    };
}

define_ids!(
    VertexId,
    SectorId,
    SideId,
    LineId,
    SegId,
    SubSectorId,
    NodeId,
    MobjId,
    ThinkerId,
    DoorId,
    PlatId,
    FloorId,
    CeilingId,
    LightId,
);
