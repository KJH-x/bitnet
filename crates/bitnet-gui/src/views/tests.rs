use super::*;
use iced::advanced::{
    renderer::Headless,
    widget::{
        operation::{Operation, Scrollable},
        Id,
    },
};

#[derive(Default)]
struct AddressRows {
    rows: Vec<(String, Rectangle)>,
    scrollables: Vec<Rectangle>,
}

impl Operation for AddressRows {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self);
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, value: &str) {
        if value.starts_with("2001:db8:") {
            self.rows.push((value.to_owned(), bounds));
        }
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        _: Size,
        _: iced::Vector,
        _: &mut dyn Scrollable,
    ) {
        self.scrollables.push(bounds);
    }
}

#[tokio::test]
async fn connection_status_fits_four_ipv6_addresses_at_minimum_window_size() {
    let renderer =
        <iced::Renderer as Headless>::new(renderer::Settings::default(), Some("vello-cpu"))
            .await
            .unwrap();
    for language in [Language::Chinese, Language::English] {
        for address_count in [0, 1, 4, 5, 8] {
            let mut app = crate::tests::fixture();
            app.language = language;
            app.ips_revealed = true;
            let addresses = (1..=address_count)
                .map(|number| format!("2001:db8:1234:5678:9abc:def0:1234:{number}"))
                .collect::<Vec<_>>();
            app.snapshot.as_mut().unwrap().connection_ipv6.addresses = addresses
                .iter()
                .map(|address| Ipv6AddressInfo::unknown(address.parse().unwrap()))
                .collect();

            let size = Size::new(840.0, 600.0);
            let viewport = Rectangle::with_size(size);
            let limits = layout::Limits::new(size, size);
            let mut view = app.shell();
            let mut tree = Tree::empty();
            tree.diff(view.as_widget_mut());
            let node = view.as_widget_mut().layout(&mut tree, &renderer, &limits);
            let mut output = AddressRows::default();
            view.as_widget_mut().operate(
                &mut tree,
                Layout::new(&node),
                &viewport,
                &renderer,
                &mut output,
            );
            let visible = output
                .rows
                .iter()
                .map(|(value, _)| value)
                .collect::<Vec<_>>();
            assert_eq!(visible, addresses.iter().take(4).collect::<Vec<_>>());
            assert!(output.scrollables.is_empty());
            for (_, bounds) in &output.rows {
                assert!(bounds.height > 0.0);
                assert_eq!(viewport.intersection(bounds), Some(*bounds));
            }
            for pair in output.rows.windows(2) {
                assert!(pair[1].1.y >= pair[0].1.y + pair[0].1.height);
            }
        }
    }
}
