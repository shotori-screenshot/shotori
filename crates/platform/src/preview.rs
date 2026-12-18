//! Native events cross the handoff in the frontend coordinate and key types.
pub enum Input<P, K> {
    Move(P),
    Down(P),
    Up(P),
    Scroll(i32),
    Cancel,
    Escape,
    Keys(Vec<K>),
}
