//! Paintable que dibuja una fuente SVG en el color que GTK le pide.
//!
//! Los iconos simbólicos de GTK se recolorean rellenando todas las figuras, lo que
//! convierte los iconos de línea (stroke="currentColor", fill="none") en manchas
//! sólidas. Este paintable implementa `GtkSymbolicPaintable` en su lugar: GTK le
//! entrega el color de primer plano del widget, `currentColor` se sustituye por ese
//! color y el SVG se rasteriza en el tamaño solicitado. Usado en un `gtk::Image` o en
//! un `adw::StatusPage`, sigue los temas claro/oscuro, el color de la fila
//! seleccionada y los estilos atenuados exactamente como un icono del tema, a la vez
//! que mantiene los iconos de línea como líneas.

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, glib, graphene};
use std::cell::{Cell, RefCell};

include!(concat!(env!("OUT_DIR"), "/embedded_icons.rs"));

/// Rasteriza en este múltiplo del tamaño dibujado para que las pantallas HiDPI se mantengan nítidas.
const OVERSAMPLE: f64 = 2.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SvgIcon {
        pub source: Cell<&'static str>,
        /// Última textura renderizada y el (color, tamaño en píxeles) para el que se creó.
        pub cache: RefCell<Option<(String, i32, gdk::Texture)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SvgIcon {
        const NAME: &'static str = "MagnificoSvgIcon";
        type Type = super::SvgIcon;
        type Interfaces = (gdk::Paintable, gtk4::SymbolicPaintable);
    }

    impl ObjectImpl for SvgIcon {}

    impl PaintableImpl for SvgIcon {
        /// Dibuja el icono en la instantánea GTK para integrarlo en el renderizado del control.
        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            // Sin un color de GTK, dibuja en negro plano como un icono del tema.
            self.draw(snapshot, width, height, &gdk::RGBA::BLACK);
        }
    }

    impl SymbolicPaintableImpl for SvgIcon {
        /// Dibuja el SVG con la paleta simbólica para adaptarlo al tema activo.
        fn snapshot_symbolic(
            &self,
            snapshot: &gdk::Snapshot,
            width: f64,
            height: f64,
            colors: &[gdk::RGBA],
        ) {
            let color = colors.first().copied().unwrap_or(gdk::RGBA::BLACK);
            self.draw(snapshot, width, height, &color);
        }
    }

    impl SvgIcon {
        /// Renderiza el recurso SVG para representar el icono con su tamaño y colores actuales.
        fn draw(&self, snapshot: &gdk::Snapshot, width: f64, height: f64, color: &gdk::RGBA) {
            let side = width.min(height);
            if side <= 0.0 {
                return;
            }
            let pixels = (side * OVERSAMPLE).ceil() as i32;
            let key = format!(
                "#{:02x}{:02x}{:02x}",
                (color.red() * 255.0).round() as u8,
                (color.green() * 255.0).round() as u8,
                (color.blue() * 255.0).round() as u8
            );

            let cached = self
                .cache
                .borrow()
                .as_ref()
                .filter(|(c, p, _)| *c == key && *p == pixels)
                .map(|(_, _, texture)| texture.clone());
            let texture = match cached {
                Some(texture) => texture,
                None => {
                    let svg = sized_svg(self.source.get(), pixels).replace("currentColor", &key);
                    match gdk::Texture::from_bytes(&glib::Bytes::from_owned(svg.into_bytes())) {
                        Ok(texture) => {
                            self.cache.replace(Some((key, pixels, texture.clone())));
                            texture
                        }
                        Err(error) => {
                            tracing::warn!("Failed to render SVG icon: {}", error);
                            return;
                        }
                    }
                }
            };

            let snapshot = snapshot
                .downcast_ref::<gtk4::Snapshot>()
                .expect("GTK paints with a GtkSnapshot");
            let x = ((width - side) / 2.0) as f32;
            let y = ((height - side) / 2.0) as f32;
            // Conserva la transparencia del color (widgets atenuados o insensibles).
            snapshot.push_opacity(f64::from(color.alpha()));
            snapshot.append_texture(
                &texture,
                &graphene::Rect::new(x, y, side as f32, side as f32),
            );
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct SvgIcon(ObjectSubclass<imp::SvgIcon>)
        @implements gdk::Paintable, gtk4::SymbolicPaintable;
}

impl SvgIcon {
    /// Inicializa el estado y las dependencias de este componente para gestionar los iconos
    /// SVG.
    pub fn new(source: &'static str) -> Self {
        let icon: Self = glib::Object::new();
        icon.imp().source.set(source);
        icon
    }

    /// Crea un icono por su nombre integrado para reutilizar los recursos de la aplicación.
    pub fn named(name: &str) -> Option<Self> {
        embedded_svg(name)
            .or_else(|| embedded_svg(&format!("sidebar/{name}")))
            .map(Self::new)
    }
}

/// Resuelve un SVG integrado como objeto dibujable para usarlo sin depender del tema del
/// sistema.
fn embedded_paintable(icon: &str) -> Option<SvgIcon> {
    embedded_svg(icon).map(SvgIcon::new)
}

/// Construye una imagen del icono para incorporarla a botones y filas.
pub fn icon_image(icon: &str) -> gtk4::Image {
    match embedded_paintable(icon) {
        Some(paintable) => gtk4::Image::from_paintable(Some(&paintable)),
        None => gtk4::Image::from_icon_name(icon),
    }
}

/// Asigna un icono de estado para representar visualmente el resultado de una comprobación.
pub fn set_status_icon(status: &libadwaita::StatusPage, icon: &str) {
    match embedded_paintable(icon) {
        Some(paintable) => status.set_paintable(Some(&paintable)),
        None => status.set_icon_name(Some(icon)),
    }
}

/// Cambia solo el tamaño del elemento raíz del SVG para conservar las dimensiones de sus
/// figuras internas.
fn sized_svg(source: &str, pixels: i32) -> String {
    let Some(start) = source.find("<svg") else {
        return source.to_string();
    };
    let Some(len) = source[start..].find('>') else {
        return source.to_string();
    };
    let tag = &source[start..start + len];
    let mut cleaned = String::new();
    let mut rest = tag;
    // Descarta los atributos width/height existentes y conserva todo lo demás.
    while let Some(pos) = find_attr(rest) {
        cleaned.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let quote_start = after.find(['"', '\'']).unwrap_or(after.len());
        let quote = after[quote_start..].chars().next().unwrap_or('"');
        let value_end = after[quote_start + 1..]
            .find(quote)
            .map(|i| quote_start + 2 + i)
            .unwrap_or(after.len());
        rest = &after[value_end..];
    }
    cleaned.push_str(rest);
    format!(
        "{}{} width=\"{pixels}\" height=\"{pixels}\"{}",
        &source[..start],
        cleaned,
        &source[start + len..]
    )
}

/// Localiza un atributo del elemento raíz para actualizar las dimensiones del SVG sin alterar
/// otros nodos.
fn find_attr(tag: &str) -> Option<usize> {
    [
        " width=",
        " height=",
        "\twidth=",
        "\theight=",
        "\nwidth=",
        "\nheight=",
    ]
    .iter()
    .filter_map(|needle| tag.find(needle))
    .min()
}

#[cfg(test)]
mod tests {
    use super::sized_svg;

    /// Verifica que cambiar el tamaño del SVG solo modifica su elemento raíz.
    #[test]
    fn replaces_root_size_only() {
        let svg = r#"<svg xmlns="x" viewBox="0 0 24 24" width="20" height="20"><rect width="5" height="5"/></svg>"#;
        assert_eq!(
            sized_svg(svg, 40),
            r#"<svg xmlns="x" viewBox="0 0 24 24" width="40" height="40"><rect width="5" height="5"/></svg>"#
        );
    }

    /// Verifica que se añaden dimensiones al SVG cuando no están declaradas.
    #[test]
    fn adds_size_when_missing() {
        let svg = r#"<svg viewBox="0 0 24 24"><path/></svg>"#;
        assert_eq!(
            sized_svg(svg, 20),
            r#"<svg viewBox="0 0 24 24" width="20" height="20"><path/></svg>"#
        );
    }
}
