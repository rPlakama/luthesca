//! Spring pan / pinch-zoom camera math (`reader_manga`, §A.1.7).
//!
//! The reader drives a `requestAnimationFrame` loop at 60/120 fps and paints
//! the page canvas with a CSS `matrix(zoom, 0, 0, zoom, pan_x, pan_y)` transform
//! (compositor-only, no layout). This module owns the state machine:
//!
//! - pinch/ctrl-wheel changes [`Camera::zoom_at`], keeping the point under the
//!   fingers anchored;
//! - inertia flings decay exponentially and stop below a perceptual threshold;
//! - [`Camera::clamp`] keeps the page glued to the stage edges (no rubber band
//!   hole letting the user pan the artwork completely out of view).
//!
//! Every value is finite-checked: hostile pointer deltas or a `NaN` viewport can
//! never poison the transform.

/// Minimum zoom (page fully visible / contain fit 1×).
pub const MIN_ZOOM: f64 = 1.0;
/// Maximum zoom (8× is plenty for scan detail; keeps bitmaps under budget).
pub const MAX_ZOOM: f64 = 8.0;
/// Exponential velocity decay, per second (`exp(-12 * dt)` ≈ 0.905 per 60 Hz frame).
pub const PAN_DAMPING_PER_SECOND: f64 = 12.0;
/// Below this velocity (CSS px/s) the fling is considered settled.
pub const MIN_FLING_VELOCITY: f64 = 8.0;
/// Zoom easing rate (per second) for programmatic zoom changes.
pub const ZOOM_EASING_PER_SECOND: f64 = 18.0;

fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() { value } else { fallback }
}

/// Content + viewport extents used to clamp panning.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CameraLimits {
    /// Content width in CSS pixels (the fitted page/spread width at 1× zoom).
    pub content_width: f64,
    /// Content height in CSS pixels.
    pub content_height: f64,
    /// Stage width in CSS pixels.
    pub viewport_width: f64,
    /// Stage height in CSS pixels.
    pub viewport_height: f64,
}

impl CameraLimits {
    /// Builds limits (sanitized by [`CameraLimits::sanitized`]).
    #[must_use]
    pub const fn new(
        content_width: f64,
        content_height: f64,
        viewport_width: f64,
        viewport_height: f64,
    ) -> Self {
        Self {
            content_width,
            content_height,
            viewport_width,
            viewport_height,
        }
    }

    /// Replaces non-finite/negative extents with safe values.
    #[must_use]
    pub fn sanitized(self) -> Self {
        Self {
            content_width: finite_or(self.content_width, 1.0).max(1.0),
            content_height: finite_or(self.content_height, 1.0).max(1.0),
            viewport_width: finite_or(self.viewport_width, 1.0).max(1.0),
            viewport_height: finite_or(self.viewport_height, 1.0).max(1.0),
        }
    }

    /// Maximum `|pan_x|` for a zoom factor: content is centered until it
    /// overflows the stage, then both edges stay reachable.
    #[must_use]
    pub fn pan_limit_x(&self, zoom: f64) -> f64 {
        let limits = self.sanitized();
        let zoom = finite_or(zoom, MIN_ZOOM).max(MIN_ZOOM);
        ((limits.content_width * zoom - limits.viewport_width) / 2.0).max(0.0)
    }

    /// Maximum `|pan_y|` for a zoom factor.
    #[must_use]
    pub fn pan_limit_y(&self, zoom: f64) -> f64 {
        let limits = self.sanitized();
        let zoom = finite_or(zoom, MIN_ZOOM).max(MIN_ZOOM);
        ((limits.content_height * zoom - limits.viewport_height) / 2.0).max(0.0)
    }
}

/// Spring pan/zoom camera state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    zoom: f64,
    pan_x: f64,
    pan_y: f64,
    velocity_x: f64,
    velocity_y: f64,
    zoom_target: f64,
}

impl Default for Camera {
    fn default() -> Self {
        Self::new()
    }
}

impl Camera {
    /// Creates the identity camera (1× zoom, no pan).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            zoom: MIN_ZOOM,
            pan_x: 0.0,
            pan_y: 0.0,
            velocity_x: 0.0,
            velocity_y: 0.0,
            zoom_target: MIN_ZOOM,
        }
    }

    /// Current zoom factor in `[MIN_ZOOM, MAX_ZOOM]`.
    #[must_use]
    pub const fn zoom(&self) -> f64 {
        self.zoom
    }

    /// Current pan offset in CSS pixels.
    #[must_use]
    pub const fn pan(&self) -> (f64, f64) {
        (self.pan_x, self.pan_y)
    }

    /// Current pan velocity in CSS px/s (for the 120 fps loop diagnostics).
    #[must_use]
    pub const fn velocity(&self) -> (f64, f64) {
        (self.velocity_x, self.velocity_y)
    }

    /// Sets the zoom immediately (clamped), clearing any zoom easing target.
    pub fn set_zoom(&mut self, zoom: f64) {
        self.zoom = finite_or(zoom, MIN_ZOOM).clamp(MIN_ZOOM, MAX_ZOOM);
        self.zoom_target = self.zoom;
    }

    /// Sets the pan immediately (call [`Camera::clamp`] afterwards).
    pub fn set_pan(&mut self, x: f64, y: f64) {
        self.pan_x = finite_or(x, 0.0);
        self.pan_y = finite_or(y, 0.0);
        self.velocity_x = 0.0;
        self.velocity_y = 0.0;
    }

    /// Adds a pan delta (drag gesture), keeping the current fling velocity.
    pub fn pan_by(&mut self, dx: f64, dy: f64) {
        self.pan_x = finite_or(self.pan_x + finite_or(dx, 0.0), self.pan_x);
        self.pan_y = finite_or(self.pan_y + finite_or(dy, 0.0), self.pan_y);
    }

    /// Starts an inertia fling (velocity in CSS px/s).
    pub fn fling(&mut self, velocity_x: f64, velocity_y: f64) {
        self.velocity_x = finite_or(velocity_x, 0.0).clamp(-8_000.0, 8_000.0);
        self.velocity_y = finite_or(velocity_y, 0.0).clamp(-8_000.0, 8_000.0);
    }

    /// Multiplies the zoom by `factor`, keeping the content point under the
    /// anchor (CSS px relative to the stage center) fixed.
    pub fn zoom_at(&mut self, factor: f64, anchor_x: f64, anchor_y: f64) {
        let factor = finite_or(factor, 1.0).clamp(0.2, 5.0);
        let anchor_x = finite_or(anchor_x, 0.0);
        let anchor_y = finite_or(anchor_y, 0.0);
        let next = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        if (next - self.zoom).abs() <= f64::EPSILON {
            return;
        }
        // screen = pan + zoom * world  =>  world = (anchor - pan) / zoom.
        let world_x = (anchor_x - self.pan_x) / self.zoom;
        let world_y = (anchor_y - self.pan_y) / self.zoom;
        self.zoom = next;
        self.zoom_target = next;
        self.pan_x = anchor_x - world_x * next;
        self.pan_y = anchor_y - world_y * next;
        self.velocity_x = 0.0;
        self.velocity_y = 0.0;
    }

    /// Clamps zoom and pan so the artwork cannot leave the stage.
    pub fn clamp(&mut self, limits: CameraLimits) {
        let limits = limits.sanitized();
        self.zoom = finite_or(self.zoom, MIN_ZOOM).clamp(MIN_ZOOM, MAX_ZOOM);
        let limit_x = limits.pan_limit_x(self.zoom);
        let limit_y = limits.pan_limit_y(self.zoom);
        self.pan_x = finite_or(self.pan_x, 0.0).clamp(-limit_x, limit_x);
        self.pan_y = finite_or(self.pan_y, 0.0).clamp(-limit_y, limit_y);
    }

    /// Advances the spring by `dt_seconds`; returns `true` while still moving.
    ///
    /// `dt` is clamped to `[0, 0.1]` so a background tab that resumes after
    /// seconds cannot teleport the page (and a `NaN` frame is a no-op).
    pub fn step(&mut self, dt_seconds: f64) -> bool {
        let dt = finite_or(dt_seconds, 0.0).clamp(0.0, 0.1);
        if dt <= f64::EPSILON {
            return self.is_animating();
        }
        self.pan_x += self.velocity_x * dt;
        self.pan_y += self.velocity_y * dt;
        let decay = (-PAN_DAMPING_PER_SECOND * dt).exp();
        self.velocity_x *= decay;
        self.velocity_y *= decay;
        if self.velocity_x.abs() < MIN_FLING_VELOCITY {
            self.velocity_x = 0.0;
        }
        if self.velocity_y.abs() < MIN_FLING_VELOCITY {
            self.velocity_y = 0.0;
        }
        let zoom_delta = self.zoom_target - self.zoom;
        self.zoom += zoom_delta * (ZOOM_EASING_PER_SECOND * dt).min(1.0);
        if zoom_delta.abs() <= 0.000_5 {
            self.zoom = self.zoom_target;
        }
        self.is_animating()
    }

    /// `true` while a fling or zoom easing is still in flight.
    #[must_use]
    pub fn is_animating(&self) -> bool {
        self.velocity_x != 0.0
            || self.velocity_y != 0.0
            || (self.zoom_target - self.zoom).abs() > 0.000_5
    }

    /// CSS transform matrix `[a, b, c, d, e, f]` for `transform: matrix(...)`.
    #[must_use]
    pub fn matrix(&self) -> [f64; 6] {
        [self.zoom, 0.0, 0.0, self.zoom, self.pan_x, self.pan_y]
    }

    /// Returns to identity (1×, centered, no velocity).
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, expected: f64) -> bool {
        (actual - expected).abs() <= 1e-6
    }

    fn limits() -> CameraLimits {
        CameraLimits::new(400.0, 600.0, 800.0, 800.0)
    }

    #[test]
    fn default_camera_is_identity() {
        let camera = Camera::new();
        assert_eq!(camera.zoom(), 1.0);
        assert_eq!(camera.pan(), (0.0, 0.0));
        assert_eq!(camera.matrix(), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert!(!camera.is_animating());
    }

    #[test]
    fn zoom_clamps_to_the_configured_range() {
        let mut camera = Camera::new();
        camera.set_zoom(0.2);
        assert_eq!(camera.zoom(), MIN_ZOOM);
        camera.set_zoom(100.0);
        assert_eq!(camera.zoom(), MAX_ZOOM);
        camera.set_zoom(f64::NAN);
        assert_eq!(camera.zoom(), MIN_ZOOM);
    }

    #[test]
    fn zoom_at_keeps_the_anchor_point_fixed() {
        let mut camera = Camera::new();
        let (anchor_x, anchor_y) = (120.0, -80.0);
        let before = (
            (anchor_x - camera.pan().0) / camera.zoom(),
            (anchor_y - camera.pan().1) / camera.zoom(),
        );
        camera.zoom_at(2.0, anchor_x, anchor_y);
        assert_eq!(camera.zoom(), 2.0);
        let after = (
            (anchor_x - camera.pan().0) / camera.zoom(),
            (anchor_y - camera.pan().1) / camera.zoom(),
        );
        assert!(close(before.0, after.0) && close(before.1, after.1));
        camera.zoom_at(0.5, anchor_x, anchor_y);
        assert_eq!(camera.zoom(), 1.0);
    }

    #[test]
    fn zoom_at_never_escapes_the_zoom_range() {
        let mut camera = Camera::new();
        // Per-gesture factors are clamped (a hostile wheel event cannot jump
        // from 1× to 100×), and the accumulated zoom still stops at the limits.
        camera.zoom_at(100.0, 0.0, 0.0);
        assert!(camera.zoom() <= MAX_ZOOM);
        camera.set_zoom(7.0);
        camera.zoom_at(5.0, 0.0, 0.0);
        assert_eq!(camera.zoom(), MAX_ZOOM);
        for _ in 0..40 {
            camera.zoom_at(0.2, 0.0, 0.0);
        }
        assert_eq!(camera.zoom(), MIN_ZOOM);
    }

    #[test]
    fn clamp_centers_small_content_and_bounds_large_content() {
        let mut camera = Camera::new();
        camera.set_pan(500.0, -500.0);
        camera.clamp(limits());
        assert_eq!(camera.pan(), (0.0, 0.0), "content fits the stage at 1×");
        camera.set_zoom(4.0);
        camera.set_pan(10_000.0, -10_000.0);
        camera.clamp(limits());
        // content 400*4 = 1600 wide in an 800 stage => ±400.
        assert!(close(camera.pan().0, 400.0));
        // content 600*4 = 2400 tall in an 800 stage => ±800.
        assert!(close(camera.pan().1, -800.0));
    }

    #[test]
    fn pan_limits_are_zero_when_content_fits() {
        let limits = CameraLimits::new(400.0, 600.0, 800.0, 800.0);
        assert_eq!(limits.pan_limit_x(1.0), 0.0);
        assert_eq!(limits.pan_limit_y(1.0), 0.0);
        assert_eq!(limits.pan_limit_x(4.0), 400.0);
        assert_eq!(limits.sanitized().viewport_width, 800.0);
        let hostile = CameraLimits::new(f64::NAN, -1.0, 0.0, f64::INFINITY).sanitized();
        assert!(hostile.content_width >= 1.0 && hostile.content_height >= 1.0);
        assert!(hostile.viewport_width >= 1.0 && hostile.viewport_height >= 1.0);
    }

    #[test]
    fn pan_by_accumulates_and_ignores_nan() {
        let mut camera = Camera::new();
        camera.pan_by(30.0, -10.0);
        camera.pan_by(f64::NAN, 5.0);
        assert_eq!(camera.pan(), (30.0, -5.0));
    }

    #[test]
    fn fling_decays_and_settles() {
        let mut camera = Camera::new();
        camera.fling(1_200.0, -900.0);
        assert!(camera.is_animating());
        let mut frames = 0;
        let mut last_speed = camera.velocity();
        while camera.is_animating() && frames < 600 {
            camera.step(1.0 / 120.0);
            let (vx, vy) = camera.velocity();
            assert!(
                vx.abs() <= last_speed.0.abs() + 1e-9,
                "damping is monotonic"
            );
            last_speed = (vx, vy);
            frames += 1;
        }
        assert!(frames < 600, "fling settles within ~5 s");
        assert!(!camera.is_animating());
        assert_eq!(camera.velocity(), (0.0, 0.0));
        assert!(camera.pan().0.is_finite() && camera.pan().1.is_finite());
    }

    #[test]
    fn step_handles_hostile_dt() {
        let mut camera = Camera::new();
        camera.fling(100.0, 100.0);
        let before = camera.pan();
        camera.step(f64::NAN);
        assert_eq!(camera.pan(), before, "NaN dt is a no-op");
        camera.step(10.0); // clamped to 0.1s
        assert!(camera.pan().0 > before.0);
        camera.step(-5.0);
        assert!(camera.pan().0.is_finite());
    }

    #[test]
    fn matrix_tracks_zoom_and_pan() {
        let mut camera = Camera::new();
        camera.set_zoom(2.5);
        camera.pan_by(12.0, -7.0);
        assert_eq!(camera.matrix(), [2.5, 0.0, 0.0, 2.5, 12.0, -7.0]);
    }

    #[test]
    fn reset_restores_identity() {
        let mut camera = Camera::new();
        camera.set_zoom(3.0);
        camera.pan_by(100.0, 100.0);
        camera.reset();
        assert_eq!(camera, Camera::new());
    }
}
