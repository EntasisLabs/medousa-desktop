//! Compact browse controls; callers own content, availability and actions.
use crate::{menus::Menu, native_style as visual, workshops::BrowseSource};
use rndr_core::*;
use rndr_ui::{
    Token, UiId,
    controls::{self, ButtonProps, HostIntent},
};

pub(crate) fn scope_contains(scope: Option<&str>, source: &BrowseSource) -> bool {
    scope.is_none_or(|owner| source.owner.as_deref() == Some(owner))
}

pub(crate) fn scope_button(w: &mut World, parent: Entity, id: u64, label: &str) -> Entity {
    let mut props = ButtonProps::new(
        format!("{label}  {}", Icon::ChevronDown.scalar()),
        HostIntent::Command(id),
    );
    props.name = Some(format!("Filter by workshop: {label}"));
    props.variant = controls::ButtonVariant::Quiet;
    let h = controls::Button::mount(w, parent, UiId(id), props).unwrap();
    w.get_mut::<Layout>(h.root).unwrap().height = Size::Px(32.);
    w.get_mut::<Label>(h.label).unwrap().overflow = TextOverflow::Ellipsis;
    w.insert(
        h.root,
        visual::FitLabel {
            label: h.label,
            extra: 6.,
            min: 64.,
            max: 144.,
        },
    );
    h.root
}

pub(crate) fn scope_menu(
    sources: &[BrowseSource],
    current: Option<&str>,
    pick: fn(&mut World, Option<String>),
) -> Menu {
    let mut menu = Menu::default()
        .item("All workshops", move |w| pick(w, None))
        .checked(current.is_none());
    for source in sources {
        let Some(owner) = source.owner.clone().filter(|o| !o.is_empty()) else {
            continue;
        };
        let checked = current == Some(owner.as_str());
        let label = if source.route.is_none() {
            format!("{} (unavailable)", source.label)
        } else {
            source.label.clone()
        };
        menu = menu
            .item(label, move |w| pick(w, Some(owner)))
            .checked(checked);
    }
    menu
}

pub(crate) fn search_field(w: &mut World, parent: Entity, placeholder: &str, name: &str) -> Entity {
    let field = w.spawn((
        Layout {
            width: Size::Fill,
            height: Size::Px(32.),
            ..Layout::row()
        },
        Label::new(""),
        Focusable,
        TextField,
        Placeholder::new(placeholder),
    ));
    set_parent(w, field, parent);
    w.insert(
        field,
        Semantics {
            name: Some(name.into()),
            ..Default::default()
        },
    );
    w.insert(
        field,
        LabelBox {
            inset_x: 10.,
            inset_y: 6.,
            min_height: 32.,
        },
    );
    visual::plane(w, field, visual::canvas());
    w.insert(field, visual::SemanticBorder(visual::stroke()));
    w.insert(field, Radius(visual::CONTROL_RADIUS));
    field
}

pub(crate) fn warning_button(w: &mut World, parent: Entity, id: u64, name: &str) -> Entity {
    let h = visual::icon_action(w, parent, id, Icon::CircleAlert, name, true);
    w.insert(h.label, WarningGlyph);
    h.root
}

pub(crate) fn warning_menu(details: &[String], retry: fn(&mut World)) -> Menu {
    let mut menu = Menu::default().heading("Workshop results unavailable");
    for detail in details {
        menu = menu.item(detail.clone(), |_| {}).enabled(false);
    }
    menu.separator().item("Retry unavailable workshops", retry)
}

#[derive(Clone, Copy)]
struct WarningGlyph;
impl Component for WarningGlyph {}
pub(crate) fn chrome(w: &mut World) {
    let ink = visual::color(w, Token::WarningText);
    for e in w.entities_with::<WarningGlyph>() {
        if let Some(label) = w.get_mut::<Label>(e) {
            label.color = Some(ink);
        }
    }
}
