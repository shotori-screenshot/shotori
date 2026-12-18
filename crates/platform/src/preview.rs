//! Native events cross the handoff in the frontend coordinate and key types.
pub enum Input<P, K> {
    Move(P),
    Down(P),
    Up(P),
    SecondaryDown,
    /// Vertical motion in frontend logical pixels, positive upwards.
    Scroll {
        position: P,
        pixels: f32,
    },
    Closed,
    Escape,
    Keys(Vec<K>),
}
