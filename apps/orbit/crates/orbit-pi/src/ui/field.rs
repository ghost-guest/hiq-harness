//! Shared input fields: the frame, a [`TextField`] around a `ComposerInput`,
//! the picker search head, and a [`FormRow`] that labels a control.
//!
//! The input itself stays the `ComposerInput` entity (IME, selection,
//! placeholders resolved at paint through `with_placeholder_key`); these own
//! only what surrounds it.

use crate::theme::{
    tokens::{input, picker, DynamicSpacing, TextSize},
    Theme,
};
use crate::ui::icon::icon;
use gpui::{
    div, AnyElement, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, Styled,
};

/// A text field's box, Zed's `InputField`: at least 32px tall, `px_2`
/// `py_1p5`, a 1px hairline, [`input::RADIUS`], and Default-size text, which the
/// `ComposerInput` inside inherits. Callers set the fill (and a focus border)
/// and give the input a `flex_1` wrapper when an icon shares the row.
pub(crate) fn input_field_frame<E: Styled>(el: E, theme: &Theme) -> E {
    // The field's own recessed face: the palette's `background` on an opaque
    // surface, a faint glass well on glass (`Theme::control_inset`), so a
    // field never sits on frost as a solid hole. A caller that needs another
    // fill sets it after this and routes it through `control_inset` too.
    el.bg(theme.control_inset(theme.background))
        .min_h(input::min_height(theme))
        .px(input::padding_x(theme))
        .py(input::padding_y(theme))
        .flex()
        .items_center()
        .gap(input::gap(theme))
        .rounded(input::RADIUS.px(theme))
        .border_1()
        .border_color(theme.hairline())
        .text_size(TextSize::Default.px(theme))
}

/// A field's label, Zed's `InputField` label: Small text.
pub(crate) fn input_label(label: impl Into<SharedString>, theme: &Theme) -> gpui::Div {
    div().text_size(input::LABEL.px(theme)).child(label.into())
}

/// A picker's search row, Zed's picker head: 36px tall, `px_2p5`, a hairline
/// below, and Default-size input text. Put the `ComposerInput` in a
/// `flex_1` child; a leading search icon takes `IconSize::Small`.
pub(crate) fn picker_search_frame<E: Styled>(el: E, theme: &Theme) -> E {
    el.flex_none()
        .h(picker::search_height(theme))
        .px(picker::search_padding_x(theme))
        .flex()
        .items_center()
        .gap(input::gap(theme))
        .overflow_hidden()
        .border_b_1()
        .border_color(theme.hairline())
        .text_size(TextSize::Default.px(theme))
}

/// The search field every picker, menu and filter shares: the picker head
/// ([`picker_search_frame`]), a muted search glass, and `input` (a
/// `ComposerInput` entity, whose placeholder resolves at paint through
/// `with_placeholder_key`) filling the rest of the row. Callers add a test
/// selector, a width or an ink.
pub(crate) fn search_field(input: impl IntoElement, theme: &Theme) -> gpui::Div {
    picker_search_frame(div(), theme)
        .child(icon(
            "icons/search.svg",
            input::ICON.px(theme),
            theme.text_muted,
        ))
        .child(div().flex_1().min_w_0().child(input))
}

/// A text field: [`input_field_frame`] at full width on `fill`, with the
/// input filling the row. The fill is the caller's because it depends on what
/// the field sits on (`background` inside a card, `surface_secondary` on a
/// page).
///
/// ```ignore
/// TextField::new(self.name_input.clone(), theme.background).render(&theme)
/// TextField::new(body_input, theme.surface_secondary).multiline(px(96.)).render(&theme)
/// ```
pub(crate) struct TextField {
    input: AnyElement,
    fill: Hsla,
    min_h: Option<Pixels>,
}

impl TextField {
    pub(crate) fn new(input: impl IntoElement, fill: Hsla) -> Self {
        Self {
            input: input.into_any_element(),
            fill,
            min_h: None,
        }
    }

    /// A multi-line field at least `min_h` tall (never below the one-line
    /// height). Its input column stretches to the whole box, so a click
    /// anywhere in the field lands in the text, not only on its first line.
    pub(crate) fn multiline(mut self, min_h: Pixels) -> Self {
        self.min_h = Some(min_h);
        self
    }

    pub(crate) fn render(self, theme: &Theme) -> gpui::Div {
        let frame = input_field_frame(div(), theme)
            .w_full()
            .min_w_0()
            .bg(theme.control_inset(self.fill));
        match self.min_h {
            None => frame.child(div().flex_1().min_w_0().child(self.input)),
            Some(min_h) => {
                // `input_field_frame` centres a one-line input; GPUI 0.2.2
                // has no `items_stretch`, so set the alignment directly.
                let mut frame = frame.min_h(min_h.max(input::min_height(theme)));
                frame.style().align_items = Some(gpui::AlignItems::Stretch);
                frame.child(div().flex_1().min_w_0().flex().flex_col().child(self.input))
            }
        }
    }
}

/// A labelled form control: the label (Small, medium, secondary ink) with an
/// optional action at its right edge and an optional hint under it, then the
/// control, then an optional help line. Padding is the caller's: a form row
/// sits in a dialog body, a settings card or a page.
///
/// ```ignore
/// FormRow::new(tr!("worktree.field.name"), TextField::new(input, theme.background).render(&theme))
///     .hint(tr!("worktree.field.name_hint"))
///     .render(&theme)
/// ```
pub(crate) struct FormRow {
    label: SharedString,
    hint: Option<SharedString>,
    action: Option<AnyElement>,
    control: AnyElement,
    help: Option<AnyElement>,
}

impl FormRow {
    pub(crate) fn new(label: impl Into<SharedString>, control: impl IntoElement) -> Self {
        Self {
            label: label.into(),
            hint: None,
            action: None,
            control: control.into_any_element(),
            help: None,
        }
    }

    /// A quiet line under the label: what the field is for.
    pub(crate) fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// A control at the label row's right edge (a "Generate" button).
    pub(crate) fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }

    /// A line under the control — validation, a count, a resolved value. The
    /// caller builds it, because its ink can carry state (a warning).
    pub(crate) fn help(mut self, help: impl IntoElement) -> Self {
        self.help = Some(help.into_any_element());
        self
    }

    pub(crate) fn render(self, theme: &Theme) -> gpui::Div {
        let head = form_label_with(self.label, self.hint, self.action, theme);
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(input::gap(theme))
            .child(head)
            .child(self.control)
            .children(self.help)
    }
}

/// A form row's head on its own — the label and an optional hint — for a
/// control group that is not a single field (a row of choice chips).
pub(crate) fn form_label(
    label: impl Into<SharedString>,
    hint: Option<SharedString>,
    theme: &Theme,
) -> gpui::Div {
    form_label_with(label.into(), hint, None, theme)
}

fn form_label_with(
    label: SharedString,
    hint: Option<SharedString>,
    action: Option<AnyElement>,
    theme: &Theme,
) -> gpui::Div {
    let label = input_label(label, theme)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_secondary);
    let label = match action {
        Some(action) => div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(DynamicSpacing::Base08.px(theme))
            .child(label)
            .child(action),
        None => label,
    };
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(DynamicSpacing::Base02.px(theme))
        .child(
            label
                .w_full()
                .min_w_0()
                .debug_selector(|| "form-row-label".to_string()),
        )
        .children(hint.map(|hint| {
            div()
                .w_full()
                .min_w_0()
                .text_size(TextSize::XSmall.px(theme))
                .text_color(theme.text_muted)
                .whitespace_normal()
                .child(hint)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemeId;
    use gpui::AppContext;

    #[test]
    fn a_multiline_field_stretches_its_input_and_never_shrinks_below_one_line() {
        let theme = Theme::for_id(ThemeId::ALL[0]);
        let mut one_line = TextField::new(div(), theme.background).render(&theme);
        let mut tall = TextField::new(div(), theme.background)
            .multiline(gpui::px(1.))
            .render(&theme);
        let (one_line, tall) = (one_line.style(), tall.style());
        assert_eq!(tall.align_items, Some(gpui::AlignItems::Stretch));
        assert_ne!(one_line.align_items, Some(gpui::AlignItems::Stretch));
        assert_eq!(
            tall.min_size.height, one_line.min_size.height,
            "floor is one line"
        );
        assert_eq!(one_line.background, Some(theme.background.into()));
    }

    /// The shared frame owns the field's face, so a field built on it is a
    /// glass well on glass and the palette's `background` everywhere else —
    /// and no surface paints that face again as an opaque slab.
    #[test]
    fn the_field_frame_is_a_glass_well_on_glass() {
        use crate::theme::SurfaceTreatment;
        let base = Theme::dark();
        let glass = base.with_wallpaper(SurfaceTreatment {
            active: true,
            ..SurfaceTreatment::OPAQUE
        });
        for theme in [base, glass] {
            let mut field = input_field_frame(div(), &theme);
            assert_eq!(
                field.style().background,
                Some(theme.control_inset(theme.background).into())
            );
        }
        assert!(glass.control_inset(glass.background).a < 0.5);
        for (name, source) in [
            ("settings", include_str!("../app/settings.rs")),
            ("mcp", include_str!("../app/mcp_ui.rs")),
            ("view", include_str!("../app/view.rs")),
            ("session", include_str!("../app/session.rs")),
        ] {
            for (ix, _) in source.match_indices("input_field_frame(div(), &theme)") {
                let window = &source[ix..(ix + 900).min(source.len())];
                assert!(
                    !window.contains(".bg(theme.background)"),
                    "{name} repaints a field's face opaque"
                );
            }
        }
    }

    #[gpui::test]
    fn form_row_labels_use_the_full_control_width(cx: &mut gpui::TestAppContext) {
        struct Layout;

        impl gpui::Render for Layout {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                _: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let theme = Theme::for_id(ThemeId::ALL[0]);
                div()
                    .w(gpui::px(640.))
                    .p(gpui::px(16.))
                    .flex()
                    .flex_col()
                    .child(
                        FormRow::new(
                            "自建中继地址",
                            div()
                                .debug_selector(|| "form-row-control".to_string())
                                .w_full()
                                .h(gpui::px(36.)),
                        )
                        .hint("这是足够长的提示文字，不能按单字宽度竖排")
                        .render(&theme),
                    )
            }
        }

        let cx = cx.add_empty_window();
        let view = cx.update(|_, cx| cx.new(|_| Layout));
        let _ = cx.draw(
            gpui::point(gpui::px(0.), gpui::px(0.)),
            gpui::size(gpui::px(700.), gpui::px(300.)),
            |_, _| view,
        );
        let label = cx.debug_bounds("form-row-label").expect("label laid out");
        let control = cx
            .debug_bounds("form-row-control")
            .expect("control laid out");
        assert!(
            label.size.width >= control.size.width - gpui::px(1.),
            "label must use the control width: {label:?} vs {control:?}"
        );
    }
}
