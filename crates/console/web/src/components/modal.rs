//! Modal shell from the design-system catalog.

use sycamore::prelude::*;

/// Props for [`Modal`].
#[derive(Props)]
pub(crate) struct ModalProps {
    title_id: &'static str,
    title: &'static str,
    children: Children,
}

/// Modal dialog shell (`fe-dialog` catalog component).
#[component]
pub(crate) fn Modal(props: ModalProps) -> View {
    let title_id = props.title_id;
    let title = props.title;
    let body = props.children.call();
    let open_attrs = super::bare_marker("open");
    let close_attrs = super::bare_marker("data-close-dialog");
    view! {
        dialog(class="fe-dialog", "aria-modal"="true", "aria-labelledby"=title_id, ..open_attrs) {
            div(class="fe-dialog__head") {
                h2(class="fe-dialog__title", id=title_id) { (title) }
                button(class="fe-close", r#type="button", "aria-label"="Close", ..close_attrs) { "×" }
            }
            div(class="fe-dialog__body") {
                (body)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssr;

    #[test]
    fn modal_renders_open_dialog_attributes() {
        let html = ssr::render(|| {
            view! {
                Modal(title_id="title-id", title="Title") {
                    p { "body" }
                }
            }
        });
        assert!(
            html.starts_with(r#"<dialog class="fe-dialog""#),
            "case=dialog class: {html}"
        );
        assert!(
            html.contains(r#"aria-modal="true""#),
            "case=aria-modal: {html}"
        );
        assert!(
            html.contains(r#"aria-labelledby="title-id""#),
            "case=labelledby: {html}"
        );
        assert!(html.contains(" open"), "case=open boolean: {html}");
        assert!(!html.contains("open="), "case=bare open attr: {html}");
        assert!(
            html.contains(r#"<h2 class="fe-dialog__title" id="title-id">Title</h2>"#),
            "case=title: {html}"
        );
        assert!(
            html.contains(r#"class="fe-close""#),
            "case=close button: {html}"
        );
        assert!(
            html.contains(r#"<div class="fe-dialog__body"><p>body</p></div>"#),
            "case=children: {html}"
        );
    }
}
