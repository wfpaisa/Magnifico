// Adapted from Purge DeletionProgress.swift (MIT, © 2026 Jithin Sabu).
// See THIRD_PARTY_LICENSES.md.
//! El mapa visible muestra la actividad. Las vistas sin mapa conservan su diálogo.

use super::dialogs;
use super::scan_overview::format_size;
use crate::i18n::{tr, tr_args};
use crate::services::CleanProgress;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

struct Inline {
    overlay: gtk4::Overlay,
    controls: gtk4::Box,
    grid: super::overview_grid::Grid,
    until: std::time::Instant,
}

pub struct CleanProgressWindow {
    inline: Option<Inline>,
    window: Option<adw::Window>,
    parent: Option<glib::WeakRef<super::MainWindow>>,
    timer: Option<glib::SourceId>,
}

impl CleanProgressWindow {
    /// Presenta el progreso de la limpieza para informar del trabajo activo y sus resultados
    /// parciales.
    pub fn show(
        parent: Option<&gtk4::Window>,
        total_bytes: u64,
        total_files: usize,
        progress: Arc<CleanProgress>,
    ) -> Self {
        let main = parent.and_then(|p| p.downcast_ref::<super::MainWindow>());
        if let Some(main) = main {
            main.begin_cleaning();
            if let Some((overlay, grid)) = main.cleanup_surface() {
                let controls = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
                controls.set_halign(gtk4::Align::Center);
                controls.set_valign(gtk4::Align::End);
                controls.set_margin_bottom(20);
                controls.add_css_class("toolbar");
                controls.add_css_class("card");
                let bar = gtk4::ProgressBar::new();
                bar.set_valign(gtk4::Align::Center);
                bar.set_margin_start(10);
                bar.set_visible(false);
                controls.append(&bar);
                let stop = gtk4::Button::with_label(&tr("Cancel"));
                let cancel = progress.cancelled.clone();
                stop.connect_clicked(move |button| {
                    cancel.store(true, Ordering::Relaxed);
                    button.set_sensitive(false);
                    button.set_label(&tr("Cancelling…"));
                });
                controls.append(&stop);
                if let Some(shell) = overlay.child() {
                    shell.set_sensitive(false);
                }
                controls.set_visible(false);
                overlay.add_overlay(&controls);
                let reveal = controls.clone();
                let duration = crate::theme::transition_duration(grid.widget(), 800);
                grid.set_checking(duration > 0);
                let until = std::time::Instant::now() + Duration::from_millis(duration.into());
                let timer = glib::timeout_add_local(Duration::from_millis(100), move || {
                    if !reveal.is_visible() {
                        reveal.set_visible(true);
                        stop.grab_focus();
                    }
                    let simulated = progress.simulated_percent.load(Ordering::Relaxed);
                    let fraction = if simulated > 0 {
                        simulated as f64 / 100.0
                    } else if total_bytes > 0 {
                        progress.bytes_done.load(Ordering::Relaxed) as f64 / total_bytes as f64
                    } else {
                        progress.files_done.load(Ordering::Relaxed) as f64
                            / total_files.max(1) as f64
                    };
                    if std::time::Instant::now() >= until && fraction > 0.0 {
                        bar.set_visible(true);
                        bar.set_fraction(fraction.min(1.0));
                    }
                    glib::ControlFlow::Continue
                });
                return Self {
                    inline: Some(Inline {
                        overlay,
                        controls,
                        grid,
                        until,
                    }),
                    window: None,
                    parent: Some(main.downgrade()),
                    timer: Some(timer),
                };
            }
        }
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        content.set_valign(gtk4::Align::Center);
        content.set_margin_top(36);
        content.set_margin_bottom(36);
        content.set_margin_start(48);
        content.set_margin_end(48);

        let big = gtk4::Label::new(Some(&format_size(0)));
        big.add_css_class("title-1");
        big.add_css_class("clean-progress-number");
        let of_total = gtk4::Label::new(Some(&tr_args(
            "of {size}",
            &[("{size}", &format_size(total_bytes))],
        )));
        of_total.add_css_class("dim-label");
        let bar = gtk4::ProgressBar::new();
        bar.set_margin_top(12);
        bar.add_css_class("pc-cleaning-bar");
        content.set_hexpand(true);
        content.set_vexpand(true);
        content.set_halign(gtk4::Align::Fill);
        let simulation = crate::services::simulation::active();
        let status = gtk4::Label::new(Some(&tr(if simulation {
            "Simulación · Analizando…"
        } else {
            "Scanning…"
        })));
        status.add_css_class("dim-label");

        let stages = gtk4::Stack::new();
        stages.set_transition_type(gtk4::StackTransitionType::Crossfade);
        stages.set_transition_duration(160);
        let particles = super::cleanup_fx::Spinner::spinning_widget(48);
        particles.set_content_width(144);
        particles.set_valign(gtk4::Align::Center);
        stages.add_named(&particles, Some("checking"));
        let measured = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        measured.append(&big);
        measured.append(&of_total);
        measured.append(&bar);
        stages.add_named(&measured, Some("progress"));
        content.append(&stages);
        content.append(&status);
        let stop = gtk4::Button::with_label(&tr("Cancel"));
        let cancel = progress.cancelled.clone();
        let message = status.clone();
        stop.connect_clicked(move |button| {
            cancel.store(true, Ordering::Relaxed);
            button.set_sensitive(false);
            message.set_text(&tr("Cancelling…"));
        });
        content.append(&stop);
        let window = adw::Window::builder()
            .modal(true)
            .deletable(false)
            .default_width(420)
            .default_height(270)
            .build();
        if simulation {
            window.set_title(Some("Simulación"));
        }
        window.set_transient_for(parent);
        dialogs::prepare_window(&window);
        window.set_content(Some(&content));
        // Evita parpadeos si la limpieza termina antes del primer refresco.
        let dialog = window.clone();
        let mut shown = false;
        let mut measuring = false;

        let timer = glib::timeout_add_local(Duration::from_millis(100), move || {
            if !shown {
                dialog.present();
                shown = true;
            }
            let bytes = progress.bytes_done.load(Ordering::Relaxed);
            let files = progress.files_done.load(Ordering::Relaxed);
            let simulated = progress.simulated_percent.load(Ordering::Relaxed);
            // En modo real solo se usan los contadores del trabajador. El botón
            // de cancelación permanece accesible en ambas fases.
            if !measuring {
                if bytes == 0 && files == 0 && simulated == 0 {
                    return glib::ControlFlow::Continue;
                }
                measuring = true;
                stages.set_visible_child_name("progress");
                if !progress.cancelled.load(Ordering::Relaxed) {
                    status.set_text(&tr(if simulation {
                        "Simulando eliminación…"
                    } else {
                        "Cleaning…"
                    }));
                }
            }
            if simulation && simulated > 0 {
                let fraction = simulated as f64 / 100.0;
                bar.set_fraction(fraction);
                big.set_text(&format_size((total_bytes as f64 * fraction) as u64));
                return glib::ControlFlow::Continue;
            }
            big.set_text(&format_size(bytes.min(total_bytes)));
            let fraction = if total_bytes > 0 {
                bytes as f64 / total_bytes as f64
            } else if total_files > 0 {
                files as f64 / total_files as f64
            } else {
                1.0
            };
            bar.set_fraction(fraction.clamp(0.0, 1.0));
            glib::ControlFlow::Continue
        });

        Self {
            inline: None,
            window: Some(window),
            parent: main.map(|m| m.downgrade()),
            timer: Some(timer),
        }
    }

    /// Ya no se puede cancelar. Mantiene la onda mientras se actualizan los inventarios.
    pub fn work_finished(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.remove();
            if let Some(inline) = &self.inline {
                inline.overlay.remove_overlay(&inline.controls);
            }
        }
    }

    /// Al liberar el mapa, finish_cleaning lanza las partículas en el mismo fotograma.
    pub async fn close(mut self) {
        self.work_finished();
        if let Some(inline) = self.inline {
            // El trabajo ya terminó. Solo la presentación espera a que pase la onda.
            if let Some(remaining) = inline
                .until
                .checked_duration_since(std::time::Instant::now())
            {
                glib::timeout_future(remaining).await;
            }
            inline.grid.set_checking(false);
            if let Some(shell) = inline.overlay.child() {
                shell.set_sensitive(true);
            }
        }
        if let Some(window) = self.window {
            window.destroy();
        }
        if let Some(parent) = self.parent.and_then(|p| p.upgrade()) {
            parent.finish_cleaning();
        }
    }
}
