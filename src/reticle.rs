//! Player 2's aim reticle and target highlight, drawn on the game's UI through a small Scaleform
//! movie (`movie/reticle.gfx`, source `movie/Main.hx`).

use alloc::string::String;
use core::fmt::Write;

use viper::camera::CameraView;
use viper::{Game, Movie, MovieArg, Vec3};
use viper_rt::math;
use viper_rt::ui;

static RETICLE_GFX: &[u8] = include_bytes!("../movie/reticle.gfx");

/// What the movie draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Player 2's crosshair (blue), where P2's gun points.
    Reticle = 0,
    /// The target P2's aim locked on (red brackets).
    Locked = 1,
    /// The target P2 would melee (amber brackets).
    InReach = 2,
}

/// Screen position (UI pixels) of `at` seen from `view`, and a size factor; `None` when behind the
/// camera or off screen. `tan_half_v`: tangent of half the vertical field of view.
pub fn project(view: &CameraView, at: Vec3, ui_w: f32, ui_h: f32) -> Option<(f32, f32, f32)> {
    let [right, fwd, up] = math::basis_of(view.rotation);
    let fov = if view.fov.is_finite() && view.fov > 1.0 && view.fov < 170.0 { view.fov } else { 50.0 };
    let tan_half_v = libm_tan((fov * 0.5).to_radians());
    let tan_half_h = tan_half_v * (ui_w / ui_h);
    let d = at - view.position;
    let depth = d.dot(fwd);
    if depth <= 0.35 {
        return None;
    }
    let nx = d.dot(right) / (depth * tan_half_h);
    let ny = d.dot(up) / (depth * tan_half_v);
    if !nx.is_finite() || !ny.is_finite() || nx.abs() > 1.05 || ny.abs() > 1.05 {
        return None;
    }
    let scale = (14.0 / (depth + 6.0)).clamp(0.55, 1.4);
    Some(((0.5 + 0.5 * nx) * ui_w, (0.5 - 0.5 * ny) * ui_h, scale))
}

/// `tan` without libm: `sin / cos` from the forward vector (`forward(h) = (-sin h, cos h, 0)`).
fn libm_tan(x: f32) -> f32 {
    let f = math::forward(x);
    if f.y.abs() < 1e-4 {
        return 1e4;
    }
    -f.x / f.y
}

pub struct Reticle {
    movie: Option<Movie>,
    failed: bool,
    shown: bool,
    frame: String,
    last: String,
}

impl Default for Reticle {
    fn default() -> Self {
        Self::new()
    }
}

impl Reticle {
    pub const fn new() -> Self {
        Self { movie: None, failed: false, shown: false, frame: String::new(), last: String::new() }
    }

    /// Draws `marks` (world points) this frame; an empty list hides the overlay.
    pub fn draw(&mut self, g: &Game<'_>, marks: &[(Mark, Vec3)]) {
        if marks.is_empty() {
            self.hide(g);
            return;
        }
        if self.movie.is_none() {
            if self.failed {
                return;
            }
            match g.load_movie(RETICLE_GFX) {
                Ok(m) => self.movie = Some(m),
                Err(e) => {
                    self.failed = true;
                    viper::log!("couch-coop: reticle movie failed to load: {e}");
                    return;
                }
            }
        }
        let Some(mv) = self.movie.as_mut() else { return };
        if !mv.ready(g) {
            return;
        }
        if !self.shown {
            if mv.show(g).is_err() {
                return;
            }
            let _ = mv.call(g, "root.setVisible", &[MovieArg::Bool(true)]);
            self.shown = true;
            self.last.clear();
        }
        // SAFETY: called from the game hook.
        let (w, h) = unsafe { ui::ui_size() }.unwrap_or((1920.0, 1080.0));
        let (w, h) = if w.is_finite() && h.is_finite() && w >= 320.0 && h >= 240.0 { (w, h) } else { (1920.0, 1080.0) };
        let ui_scale = (h / 1080.0).clamp(0.5, 3.0);
        let view = g.rendered_camera();
        self.frame.clear();
        for &(mark, at) in marks {
            if let Some((x, y, s)) = project(&view, at, w, h) {
                if !self.frame.is_empty() {
                    self.frame.push(';');
                }
                let _ = write!(self.frame, "{},{},{},{}", mark as u8, x as i32, y as i32, (s * ui_scale * 100.0) as i32);
            }
        }
        if self.frame != self.last {
            let _ = mv.call(g, "root.setFrame", &[MovieArg::Str(&self.frame)]);
            core::mem::swap(&mut self.last, &mut self.frame);
        }
    }

    pub fn hide(&mut self, g: &Game<'_>) {
        if self.shown {
            if let Some(mv) = self.movie.as_mut() {
                let _ = mv.call(g, "root.setFrame", &[MovieArg::Str("")]);
                let _ = mv.call(g, "root.setVisible", &[MovieArg::Bool(false)]);
            }
            self.shown = false;
            self.last.clear();
        }
    }

    /// Unloads the movie (co-op stopped, mod unloading).
    pub fn release(&mut self, g: &Game<'_>) {
        self.hide(g);
        if let Some(mv) = self.movie.take() {
            mv.release(g);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viper::Rotation;

    #[test]
    fn projects_points_ahead_and_drops_points_behind() {
        let view = CameraView { position: Vec3::new(0.0, 0.0, 0.0), rotation: Rotation { pitch: 0.0, roll: 0.0, yaw: 0.0 }, fov: 50.0 };
        let fwd = math::look_direction(view.rotation);
        let (x, y, _) = project(&view, fwd * 10.0, 1920.0, 1080.0).expect("straight ahead is on screen");
        assert!((x - 960.0).abs() < 1.0 && (y - 540.0).abs() < 1.0, "centre: {x} {y}");
        assert!(project(&view, fwd * -10.0, 1920.0, 1080.0).is_none(), "behind the camera");
        let [right, _, up] = math::basis_of(view.rotation);
        let (x, y, _) = project(&view, fwd * 10.0 + right * 1.0 + up * 1.0, 1920.0, 1080.0).unwrap();
        assert!(x > 960.0 && y < 540.0, "right and up of centre: {x} {y}");
        assert!((libm_tan(0.5) - 0.5463).abs() < 1e-3);
    }
}
