//! Commit a verified placement to the sheet. Rejections keep the last stable anchor.

use super::sticky::stillness_grid;
use super::{
    Branch, Fold, OffsetEstimate, Placement, Refusal, RowProfile, ScrollSheet, Transition,
    sheet_log,
};

impl ScrollSheet {
    fn place_still(&mut self, frame: &[u8]) -> Fold {
        // A late column repaint can recover while the body is idle.
        // Refresh that column alone and invalidate the preview cache.
        let height = self.height();
        if !self.fixed_backdrop
            && let Some(sidebar) = &mut self.sidebar
            && sidebar.is_incomplete()
        {
            sidebar.observe(
                frame,
                (0, self.subpixel_carry),
                0,
                height,
                self.sticky.top as usize..(self.viewport_height - self.sticky.bot) as usize,
                &self.floating.frame_edge,
            );
            sidebar.composite(
                &mut self.canvas,
                self.width as usize,
                self.sticky.bot as usize,
            );
            self.floating.frame_edge.composite(
                &mut self.canvas,
                frame,
                self.state.position as usize,
            );
            self.top_shifts = self.top_shifts.saturating_add(1);
            return Fold::Shifted { dy: 0 };
        }
        Fold::Still
    }

    /// Refresh the current viewport slice in place when a micro-scroll settles
    /// closer to the integer canvas grid (`|next_carry| < |subpixel_carry|`)
    /// without advancing `state.position`.
    fn sharpen_still(&mut self, frame: &[u8], profile: &RowProfile, next_carry: f32) -> Fold {
        let subpixel_step = f64::from(next_carry) - f64::from(self.subpixel_carry);
        self.floating.advance_subpixel(subpixel_step);
        let height = self.height();
        let was_incomplete = self.sidebar.as_ref().is_some_and(|s| s.is_incomplete());
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.observe(
                frame,
                (0, next_carry),
                0,
                height,
                self.sticky.top as usize..(self.viewport_height - self.sticky.bot) as usize,
                &self.floating.frame_edge,
            );
        }
        let row = self.width as usize * 4;
        let top = self.sticky.seed_top as usize;
        let bot = self.sticky.bot as usize;
        let retained = top..self.canvas.len() / row - bot;
        let live_prefix = if self.sticky.prefix == 0 {
            0
        } else {
            ((self.sticky.prefix - 1) * profile.step.max(1) + 1).min(self.viewport_height as usize)
        };
        let prefix_rows = live_prefix.min(top);
        if prefix_rows > 0 {
            let band_bytes = prefix_rows * row;
            self.canvas[..band_bytes].copy_from_slice(&frame[..band_bytes]);
        }
        let content_end = self.viewport_height as usize - bot;
        let start = top.max(live_prefix).min(content_end);
        let pos = self.state.position as usize;
        self.floating.composite(
            &mut self.canvas,
            frame,
            self.width as usize,
            pos,
            start..content_end,
            retained,
        );
        if bot > 0 && self.state.position == self.state.max_position {
            let footer_dst = (pos + content_end) * row;
            let footer_src = content_end * row;
            self.canvas[footer_dst..footer_dst + bot * row]
                .copy_from_slice(&frame[footer_src..self.viewport_height as usize * row]);
        }
        if let Some(sidebar) = &self.sidebar {
            sidebar.composite(&mut self.canvas, self.width as usize, bot);
        }
        self.floating
            .frame_edge
            .composite(&mut self.canvas, frame, pos);
        self.subpixel_carry = next_carry;
        self.stable_profile = profile.clone();
        self.top_shifts = self.top_shifts.saturating_add(1);
        if was_incomplete {
            Fold::Shifted { dy: 0 }
        } else {
            Fold::Still
        }
    }

    pub(super) fn place(
        &mut self,
        frame: &[u8],
        profile: &RowProfile,
        placement: Placement,
    ) -> Fold {
        // Low-information guard: a near-uniform anchor cannot be aligned
        // by any translation — the
        // conservative answer is Still; a later textured frame brings
        // something to match against. Flat PDF margins hit this.
        if self.stable_profile.spread <= 1 {
            return Fold::Still;
        }
        // Position comes from ONE base: the last frame actually folded
        // into the sheet. There used to be a second, "riding" anchor
        // (every seen frame) that took over when the step outgrew the
        // matcher's window. It was a trap: a dy measured from a frame
        // the sheet never advanced to understates the displacement by
        // the lost band, so the frame was written a band too HIGH and
        // the newest-wins write painted displaced pixels over a whole
        // viewport of already-correct rows (measured: one refused frame
        // corrupted 475 rows of the canvas). A frame whose distance from
        // the stable base cannot be measured is now simply refused —
        // nothing is written, the canvas stays exactly as it was, and
        // the next frame that overlaps the (unchanged) base links up
        // again with its full displacement.
        let (estimate, effective_dy, next_carry) = match placement {
            Placement::Match(e) => {
                let exact_next = (self.state.position as f64)
                    + f64::from(self.subpixel_carry)
                    + f64::from(e.subpixel_dy);
                let rounded_next = exact_next.round() as i64;
                let effective_dy = (rounded_next - self.state.position) as i32;
                let next_carry = (exact_next - rounded_next as f64) as f32;
                if effective_dy == 0 {
                    if !self.fixed_backdrop && next_carry.abs() + 0.05 < self.subpixel_carry.abs() {
                        return self.sharpen_still(frame, profile, next_carry);
                    }
                    // Sub-half-pixel micro-scroll away from integer phase:
                    // leave `stable_profile` and `subpixel_carry` untouched so
                    // subsequent micro-steps accumulate relative to the stable
                    // anchor until they cross a half-pixel boundary.
                    return self.place_still(frame);
                }
                (e, effective_dy, next_carry)
            }
            Placement::Still => return self.place_still(frame),
            Placement::Reject(reason) => return Fold::Refused(reason),
        };

        let transition = self.state.transition(effective_dy);
        let Transition {
            next,
            branch,
            growth,
        } = transition;
        if u64::from(self.viewport_height) + next.max_position as u64
            > self.options.max_height as u64
        {
            return Fold::Refused(Refusal::TooTall);
        }

        let can_latch_backdrop =
            estimate.foreground && !self.sidebar.as_ref().is_some_and(|s| s.is_independent());
        if self.fixed_backdrop || can_latch_backdrop {
            self.fixed_backdrop = true;
            self.sidebar = None;
            self.floating.frame_edge.observe_seed_prefix(frame);
            self.sticky.seed_top = self
                .sticky
                .seed_top
                .min(self.floating.frame_edge.seed_prefix_rows() as u32);
            let evidence = stillness_grid(
                &self.stable_profile,
                profile,
                &self.options,
                effective_dy,
                estimate.subpixel_dy,
                true,
            );
            if !evidence.still.is_empty() {
                self.sticky.update(&evidence);
                if let Some(t) = self.sticky.top_commit(profile, self.viewport_height) {
                    self.commit_top_band(t, frame);
                }
                if let Some(b) = self.sticky.bot_commit(profile, self.viewport_height) {
                    self.sticky.bot = b;
                }
            }
            self.place_over_backdrop(frame, profile, next.position as usize, branch, growth);
            return self.accept(profile, &estimate, effective_dy, next_carry, transition);
        }

        let had_floating = !self.floating.is_empty();
        let subpixel_step =
            f64::from(effective_dy) + f64::from(next_carry) - f64::from(self.subpixel_carry);
        self.floating
            .observe_frame_edge_subpixel(frame, effective_dy, subpixel_step);
        self.sticky.seed_top = self
            .sticky
            .seed_top
            .min(self.floating.frame_edge.seed_prefix_rows() as u32);
        if let Some(sidebar) = &mut self.sidebar {
            let prepend = if branch == Branch::Above { growth } else { 0 };
            sidebar.observe(
                frame,
                (effective_dy, next_carry),
                prepend,
                self.viewport_height + next.max_position as u32,
                self.sticky.top as usize..(self.viewport_height - self.sticky.bot) as usize,
                &self.floating.frame_edge,
            );
        }
        self.floating.observe(
            frame,
            (self.width, self.viewport_height),
            self.sidebar
                .as_ref()
                .and_then(|sidebar| sidebar.overlay_bounds()),
        );
        if had_floating || !self.floating.is_empty() {
            // Occlusion repair changes pixels even inside a stationary preview.
            self.top_shifts = self.top_shifts.saturating_add(1);
        }

        // Sticky evidence rides on the same accepted match — stillness
        // is only meaningful against the base that produced it, and the
        // displacement probe needs the step that was accepted.
        {
            let evidence = stillness_grid(
                &self.stable_profile,
                profile,
                &self.options,
                effective_dy,
                estimate.subpixel_dy,
                false,
            );
            if !evidence.still.is_empty() {
                self.sticky.update(&evidence);
                if let Some(t) = self.sticky.top_commit(profile, self.viewport_height) {
                    self.commit_top_band(t, frame);
                }
                if let Some(b) = self.sticky.bot_commit(profile, self.viewport_height) {
                    self.sticky.bot = b;
                }
            }
        }

        let row = self.width as usize * 4;
        let top = self.sticky.seed_top as usize;
        let prepend = if branch == Branch::Above {
            growth as usize
        } else {
            0
        };
        let retained = top + prepend..self.canvas.len() / row - self.sticky.bot as usize + prepend;
        if branch == Branch::Above && growth > 0 {
            // Grow at the top of the CONTENT area: shift the content
            // rows down (memmove semantics — copy_within handles the
            // overlap), leaving zeroed rows above for the viewport
            // write. The band area at the physical top stays put.
            let shift = growth as usize * row;
            self.floating.insert_rows(top, growth as usize);
            self.grow_canvas(shift);
            let len = self.canvas.len();
            self.canvas
                .copy_within(top * row..len - shift, top * row + shift);
            // A tentative still prefix may contain ordinary page rules. Newly
            // exposed rows have no earlier observation to retain, so seed them
            // from the capture instead of leaving transparent holes. Their
            // provenance stays repairable until a clear observation replaces it.
            let exposed_end = (top + growth as usize).min(self.viewport_height as usize);
            self.canvas[top * row..exposed_end * row]
                .copy_from_slice(&frame[top * row..exposed_end * row]);
            self.top_shifts = self.top_shifts.saturating_add(1);
        } else if branch == Branch::Below && growth > 0 {
            self.grow_canvas(growth as usize * row);
        }
        // The live still prefix protects earlier content from a fixed bar.
        // Only seed chrome owns a reserved header; a late bar does not shift
        // the document or get copied above it. A zero prefix must remain zero,
        // and sampling may only exclude rows covered by the observed grid.
        let live_prefix = if self.sticky.prefix == 0 {
            0
        } else {
            ((self.sticky.prefix - 1) * profile.step.max(1) + 1).min(self.viewport_height as usize)
        };
        let prefix_rows = live_prefix.min(top);
        if prefix_rows > 0 {
            let band_bytes = prefix_rows * row;
            self.canvas[..band_bytes].copy_from_slice(&frame[..band_bytes]);
        }
        // Keep any reserved seed header separate from the document plane.
        // Late overlays may disappear and expose their entire former area.
        let start = top.max(live_prefix);
        // A committed BOTTOM band is chrome, not content. Excluding it
        // from the normal viewport write is what keeps a fixed footer
        // from being stamped into the middle of the long image when
        // the user scrolls back up: the footer is only written while
        // GROWING at the bottom (where it belongs), and the old footer
        // at the previous bottom is overwritten by the new content
        // write on the way down. Without this, every up-scroll left a
        // footer copy at that viewport's bottom (the old
        // "footer repeats down the canvas" limitation).
        let bot = self.sticky.bot as usize;
        let content_end = self.viewport_height as usize - bot;
        let start = start.min(content_end);
        self.floating.composite(
            &mut self.canvas,
            frame,
            self.width as usize,
            next.position as usize,
            start..content_end,
            retained,
        );
        if bot > 0 && branch == Branch::Below {
            // One footer, at the growing bottom. Appends are the only
            // branch that grows the canvas downward, so this is the
            // only place the footer's pixels are genuine content for
            // the final image; Shifted/Prepend leave the old footer
            // at the canvas bottom untouched.
            let footer_dst = (next.position as usize + content_end) * row;
            let footer_src = content_end * row;
            self.canvas[footer_dst..footer_dst + bot * row]
                .copy_from_slice(&frame[footer_src..self.viewport_height as usize * row]);
        }
        if let Some(sidebar) = &self.sidebar {
            sidebar.composite(
                &mut self.canvas,
                self.width as usize,
                self.sticky.bot as usize,
            );
            if sidebar.is_independent() {
                self.top_shifts = self.top_shifts.saturating_add(1);
            }
        }
        self.floating
            .frame_edge
            .composite(&mut self.canvas, frame, next.position as usize);
        self.accept(profile, &estimate, effective_dy, next_carry, transition)
    }

    /// A fixed backdrop is not a collection of occluding controls. Repairing
    /// its stationary edges in document coordinates makes a patchwork. Keep
    /// whole observed rows instead while still respecting sticky edge chrome
    /// (`seed_top`, live top/bottom stationary prefixes, and committed `bot`)
    /// so navbars and footers are never smeared down the sheet or stamped into
    /// interior content on return passes.
    fn place_over_backdrop(
        &mut self,
        frame: &[u8],
        profile: &RowProfile,
        position: usize,
        branch: Branch,
        growth: u32,
    ) {
        let row = self.width as usize * 4;
        let vh = self.viewport_height as usize;
        let top = self.sticky.seed_top as usize;
        let bot = self.sticky.bot as usize;
        let old_rows = self.canvas.len() / row;

        if branch == Branch::Above && growth > 0 {
            let shift = growth as usize * row;
            self.grow_canvas(shift);
            let len = self.canvas.len();
            self.canvas
                .copy_within(top * row..len - shift, top * row + shift);
            let exposed_end = (top + growth as usize).min(vh);
            self.canvas[top * row..exposed_end * row]
                .copy_from_slice(&frame[top * row..exposed_end * row]);
        } else if branch == Branch::Below && growth > 0 {
            self.grow_canvas(growth as usize * row);
        }

        let live_top =
            self.sticky
                .live_top_rows(&self.stable_profile, profile, self.options.cost_threshold);
        let prefix_rows = live_top.min(top);
        if prefix_rows > 0 {
            self.canvas[..prefix_rows * row].copy_from_slice(&frame[..prefix_rows * row]);
        }

        let already_captured_top = match branch {
            Branch::Above => 0,
            Branch::Below | Branch::Within => old_rows
                .saturating_sub(bot)
                .saturating_sub(position)
                .min(vh),
        };
        let start = top.max(live_top.min(already_captured_top));

        let live_bot = if branch == Branch::Below {
            0
        } else {
            self.sticky
                .live_bot_rows(&self.stable_profile, profile, self.options.cost_threshold)
        };
        let bot_exclude = bot.max(live_bot);
        let content_end = vh.saturating_sub(bot_exclude);
        let start = start.min(content_end);

        if start < content_end {
            let dst = (position + start) * row;
            let len = (content_end - start) * row;
            self.canvas[dst..dst + len].copy_from_slice(&frame[start * row..content_end * row]);
        }

        if bot > 0 && branch == Branch::Below {
            let footer_src = (vh - bot) * row;
            let footer_dst = (position + vh - bot) * row;
            self.canvas[footer_dst..footer_dst + bot * row]
                .copy_from_slice(&frame[footer_src..vh * row]);
        }

        self.top_shifts = self.top_shifts.saturating_add(1);
    }

    fn accept(
        &mut self,
        profile: &RowProfile,
        estimate: &OffsetEstimate,
        effective_dy: i32,
        next_carry: f32,
        Transition {
            next,
            branch,
            growth,
        }: Transition,
    ) -> Fold {
        self.state = next;
        self.subpixel_carry = next_carry;
        self.frames_accepted += 1;
        // A non-seed frame has entered the canvas; the axis can no
        // longer be swapped losslessly.
        self.axis_locked = true;
        self.last_dy = effective_dy;
        // The accepted frame is the new stable base (see `place`).
        self.stable_profile = profile.clone();
        sheet_log(format_args!(
            "#{} Match dy={} sub_dy={:.3} carry={:.3} cost={:.2} margin={:.2} branch={branch:?} growth={growth} pos={} top={} seed_top={} prefix={} fixed_backdrop={}",
            self.frames_pushed,
            effective_dy,
            estimate.subpixel_dy,
            self.subpixel_carry,
            estimate.cost,
            estimate.runner_up - estimate.cost,
            self.state.position,
            self.sticky.top,
            self.sticky.seed_top,
            self.sticky.prefix,
            self.fixed_backdrop,
        ));
        match branch {
            Branch::Below => Fold::GrewBottom {
                dy: effective_dy.unsigned_abs(),
                growth,
            },
            Branch::Above => Fold::GrewTop {
                dy: effective_dy.unsigned_abs(),
                growth,
            },
            Branch::Within => Fold::Shifted { dy: effective_dy },
        }
    }

    /// Exclude a verified top overlay without changing document coordinates.
    /// Only chrome already present in the seed owns a reserved canvas header.
    fn commit_top_band(&mut self, t: u32, frame: &[u8]) {
        // Prepends may already have moved copies of unconfirmed chrome into
        // the canvas. Only the prefix unchanged since the seed owns a header;
        // a once-blank document margin must stay eligible for content writes.
        self.sticky.seed_top = t.min(self.floating.frame_edge.seed_prefix_rows() as u32);
        let bytes = self.sticky.seed_top as usize * self.width as usize * 4;
        self.canvas[..bytes].copy_from_slice(&frame[..bytes]);
        self.sticky.top = t;
    }
}
