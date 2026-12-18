//! Logical desktop geometry. Keep subpixel edges until the raster boundary.
use std::ops::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
#[repr(transparent)]
pub struct Pixels(f32);
pub const fn px(value: f32) -> Pixels {
    Pixels(value)
}
impl From<Pixels> for f32 {
    fn from(v: Pixels) -> Self {
        v.0
    }
}
impl Pixels {
    pub const ZERO: Self = px(0.);
    pub fn abs(self) -> Self {
        px(self.0.abs())
    }
    pub fn min(self, b: Self) -> Self {
        px(self.0.min(b.0))
    }
    pub fn max(self, b: Self) -> Self {
        px(self.0.max(b.0))
    }
    pub fn clamp(self, a: Self, b: Self) -> Self {
        self.max(a).min(b)
    }
    pub fn round(self) -> Self {
        px(self.0.round())
    }
    pub fn ceil(self) -> Self {
        px(self.0.ceil())
    }
    pub fn floor(self) -> Self {
        px(self.0.floor())
    }
}
impl Add for Pixels {
    type Output = Self;
    fn add(self, b: Self) -> Self {
        px(self.0 + b.0)
    }
}
impl Sub for Pixels {
    type Output = Self;
    fn sub(self, b: Self) -> Self {
        px(self.0 - b.0)
    }
}
impl Neg for Pixels {
    type Output = Self;
    fn neg(self) -> Self {
        px(-self.0)
    }
}
impl AddAssign for Pixels {
    fn add_assign(&mut self, b: Self) {
        self.0 += b.0
    }
}
impl SubAssign for Pixels {
    fn sub_assign(&mut self, b: Self) {
        self.0 -= b.0
    }
}
impl Mul<f32> for Pixels {
    type Output = Self;
    fn mul(self, b: f32) -> Self {
        px(self.0 * b)
    }
}
impl Div<f32> for Pixels {
    type Output = Self;
    fn div(self, b: f32) -> Self {
        px(self.0 / b)
    }
}
impl Div for Pixels {
    type Output = f32;
    fn div(self, b: Self) -> f32 {
        self.0 / b.0
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point<T> {
    pub x: T,
    pub y: T,
}
pub const fn point<T>(x: T, y: T) -> Point<T> {
    Point { x, y }
}
impl<T: Add<Output = T>> Add for Point<T> {
    type Output = Self;
    fn add(self, b: Self) -> Self {
        point(self.x + b.x, self.y + b.y)
    }
}
impl<T: Sub<Output = T>> Sub for Point<T> {
    type Output = Self;
    fn sub(self, b: Self) -> Self {
        point(self.x - b.x, self.y - b.y)
    }
}
impl<T: AddAssign> AddAssign for Point<T> {
    fn add_assign(&mut self, b: Self) {
        self.x += b.x;
        self.y += b.y
    }
}
impl<T: SubAssign> SubAssign for Point<T> {
    fn sub_assign(&mut self, b: Self) {
        self.x -= b.x;
        self.y -= b.y
    }
}
impl<T: Mul<f32, Output = T>> Mul<f32> for Point<T> {
    type Output = Self;
    fn mul(self, b: f32) -> Self {
        point(self.x * b, self.y * b)
    }
}
impl<T: Div<f32, Output = T>> Div<f32> for Point<T> {
    type Output = Self;
    fn div(self, b: f32) -> Self {
        point(self.x / b, self.y / b)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size<T> {
    pub width: T,
    pub height: T,
}
pub const fn size<T>(width: T, height: T) -> Size<T> {
    Size { width, height }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounds<T> {
    pub origin: Point<T>,
    pub size: Size<T>,
}
impl<T> Bounds<T> {
    pub const fn new(origin: Point<T>, size: Size<T>) -> Self {
        Self { origin, size }
    }
}
impl Bounds<Pixels> {
    pub fn from_corners(a: Point<Pixels>, b: Point<Pixels>) -> Self {
        Self::new(a, size(b.x - a.x, b.y - a.y))
    }
    pub fn left(&self) -> Pixels {
        self.origin.x
    }
    pub fn top(&self) -> Pixels {
        self.origin.y
    }
    pub fn right(&self) -> Pixels {
        self.origin.x + self.size.width
    }
    pub fn bottom(&self) -> Pixels {
        self.origin.y + self.size.height
    }
    pub fn top_left(&self) -> Point<Pixels> {
        self.origin
    }
    pub fn top_right(&self) -> Point<Pixels> {
        point(self.right(), self.top())
    }
    pub fn bottom_right(&self) -> Point<Pixels> {
        point(self.right(), self.bottom())
    }
    pub fn bottom_left(&self) -> Point<Pixels> {
        point(self.left(), self.bottom())
    }
    pub fn center(&self) -> Point<Pixels> {
        self.origin + point(self.size.width / 2., self.size.height / 2.)
    }
    pub fn contains(&self, p: &Point<Pixels>) -> bool {
        self.left() <= p.x && p.x < self.right() && self.top() <= p.y && p.y < self.bottom()
    }
    pub fn intersect(&self, b: &Self) -> Self {
        let a = point(self.left().max(b.left()), self.top().max(b.top()));
        Self::from_corners(
            a,
            point(
                self.right().min(b.right()).max(a.x),
                self.bottom().min(b.bottom()).max(a.y),
            ),
        )
    }
    pub fn union(&self, b: &Self) -> Self {
        Self::from_corners(
            point(self.left().min(b.left()), self.top().min(b.top())),
            point(self.right().max(b.right()), self.bottom().max(b.bottom())),
        )
    }
    pub fn dilate(&self, n: Pixels) -> Self {
        let d = point(n, n);
        Self::from_corners(self.origin - d, self.bottom_right() + d)
    }
}
impl<T: Neg<Output = T>> Neg for Point<T> {
    type Output = Self;
    fn neg(self) -> Self {
        point(-self.x, -self.y)
    }
}
impl<T: Add<Output = T>> Add for Size<T> {
    type Output = Self;
    fn add(self, b: Self) -> Self {
        size(self.width + b.width, self.height + b.height)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disjoint_and_empty_bounds_cannot_receive_hits() {
        let pixel = Bounds::new(point(px(-1.), px(-1.)), size(px(1.), px(1.)));
        let distant = Bounds::new(point(px(5.), px(5.)), pixel.size);
        assert!(pixel.contains(&pixel.center()));
        assert!(!pixel.contains(&pixel.bottom_right()));
        let empty = pixel.intersect(&distant);
        assert_eq!(empty, distant.intersect(&pixel));
        assert_eq!(empty.size, Size::default());
        assert!(!empty.contains(&empty.origin));
    }

    #[test]
    fn adjacent_fractional_outputs_have_one_owner() {
        let left = Bounds::new(point(px(-100.5), px(-4.)), size(px(101.), px(80.)));
        let right = Bounds::new(left.top_right(), left.size);
        assert!(!left.contains(&right.origin));
        assert!(right.contains(&right.origin));
        assert_eq!(left.intersect(&right).size.width, px(0.));
        assert_eq!(left.union(&right).size.width, px(202.));
    }
}
