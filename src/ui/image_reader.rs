//! The viewport owns input. Only the decoded image moves, keeping the toolbar fixed.
use crate::State;
use rune::{El, Phase, Pixels, SurfaceFit, el};

pub(crate) struct Zoom {
    area: [f32; 2],
    scale: f32,
    offset: [f32; 2],
    /// Device pixels per point, zero until the viewport is laid out.
    density: f32,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            area: [0.; 2],
            scale: 1.,
            offset: [0.; 2],
            density: 0.,
        }
    }
}

impl Zoom {
    #[cfg(feature = "desktop")]
    pub(crate) fn transform(&self) -> (f32, [f32; 2]) {
        (self.scale, self.offset)
    }

    /// Fitting fills the viewport. An image smaller than it would be enlarged
    /// and blurred, so it opens at one image pixel per device pixel instead.
    fn native(&self, size: [f32; 2]) -> f32 {
        let fit = (self.area[0] / size[0]).min(self.area[1] / size[1]) * self.density;
        if fit > 1. { 1. / fit } else { 1. }
    }

    fn pan(&mut self, size: [f32; 2], offset: [f32; 2]) {
        let fit = (self.area[0] / size[0]).min(self.area[1] / size[1]) * self.native(size);
        self.offset = std::array::from_fn(|i| {
            let limit = ((size[i] * fit * self.scale - self.area[i]) / 2.).max(0.);
            offset[i].clamp(-limit, limit)
        });
    }

    fn zoom(&mut self, size: [f32; 2], anchor: [f32; 2], scale: f32) {
        let scale = scale.clamp(1., 8.);
        let offset = std::array::from_fn(|i| {
            let point = anchor[i] - self.area[i] / 2.;
            point + (self.offset[i] - point) * scale / self.scale
        });
        self.scale = scale;
        self.pan(size, offset);
    }
}

pub(crate) fn view(
    area: El,
    pixels: &Pixels,
    label: &str,
    zoom: &Zoom,
    current: fn(&mut State) -> Option<&mut Zoom>,
) -> El {
    let (w, h) = pixels.size();
    let size = [w as f32, h as f32];
    area.clip_rounded(0.)
        .label(format!(
            "{label} · {:.0}% · Double tap to {}",
            zoom.scale * 100.,
            if zoom.scale > 1. { "fit" } else { "zoom" }
        ))
        .on_layout_tx(move |s: &mut State, [_, _, w, h], tx| {
            if let Some(z) = current(s) {
                let previous = (z.offset, z.native(size));
                z.area = [w, h];
                z.density = tx.scale();
                z.pan(size, z.offset);
                if previous != (z.offset, z.native(size)) {
                    tx.instant();
                    return;
                }
            }
            tx.live_only();
        })
        .on_magnify(move |s: &mut State, event, tx| {
            let Some(z) = current(s) else { return false };
            z.zoom(size, [event.x, event.y], z.scale * (1. + event.delta));
            tx.instant();
            true
        })
        .on_drag(move |s: &mut State, drag, tx| {
            let Some(z) = current(s) else { return };
            match drag.phase {
                Phase::Down => drag.set_data_xy(z.offset),
                Phase::Move => {
                    let [x, y] = drag.data_xy();
                    z.pan(size, [x + drag.dx, y + drag.dy]);
                }
                Phase::Up
                    if !drag.cancelled() && drag.clicks == 2 && drag.dx.hypot(drag.dy) < 4. =>
                {
                    z.zoom(size, [drag.x, drag.y], if z.scale > 1. { 1. } else { 2.5 });
                }
                Phase::Up => {}
            }
            tx.instant();
        })
        .child(
            el().w_full()
                .h_full()
                .pixels_fit(pixels, SurfaceFit::Fit)
                .scale(zoom.scale * zoom.native(size))
                .offset(zoom.offset[0], zoom.offset[1]),
        )
}

#[cfg(test)]
mod tests {
    use super::Zoom;

    #[test]
    fn images_fit_without_enlarging_past_device_pixels() {
        let zoom = Zoom {
            area: [800., 600.],
            density: 2.,
            ..Default::default()
        };
        // A 1000 pixel image fitted to 800 points would cover 1600 pixels.
        let small = [1000., 500.];
        let shown = small[0] * 800. / small[0] * zoom.native(small) * zoom.density;
        assert_eq!(shown, 1000.);
        // A larger image still shrinks to fit.
        assert_eq!(zoom.native([4000., 2000.]), 1.);
        // Before layout reports the density, keep fitting.
        assert_eq!(Zoom::default().native(small), 1.);
    }
}
