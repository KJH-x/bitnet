use super::*;
use iced::{widget::canvas, Event};

struct Reveal(Option<Instant>);

impl Reveal {
    fn remaining(&self, now: Instant) -> f32 {
        self.0.map_or(0., |start| {
            let t = now.saturating_duration_since(start).as_secs_f32() / 0.22;
            if t >= 1. {
                0.
            } else {
                1. - (std::f32::consts::PI * t).cos().abs()
            }
        })
    }
}

impl canvas::Program<Message> for Reveal {
    type State = Option<Instant>;
    fn update(
        &self,
        frame: &mut Self::State,
        event: &Event,
        _: Rectangle,
        _: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let Event::Window(window::Event::RedrawRequested(now)) = event else {
            return None;
        };
        *frame = Some(*now);
        self.0
            .filter(|start| now.saturating_duration_since(*start).as_millis() < 220)
            .map(|_| canvas::Action::request_redraw())
    }
    fn draw(
        &self,
        frame: &Self::State,
        renderer: &iced::Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let r = self.remaining(frame.unwrap_or_else(Instant::now));
        if r <= 0. {
            return vec![];
        }
        renderer.project_region(bounds, 1. - r);
        vec![]
    }
}
impl App {
    pub(super) fn reveal_tile<'a>(
        &self,
        body: Element<'a, Message>,
        bit: u8,
    ) -> Element<'a, Message> {
        stack![
            body,
            canvas(Reveal(self.dashboard.transition.filter(|_| self.page
                == Page::Dashboard
                && self.confirmation.is_none()
                && self.health_detail.is_none()
                && !self.browser_detection_open
                && self.traffic_editor.is_none()
                && !self.account_editing
                && self.network_prompt.is_none()
                && self.quick_login.is_none()
                && self.dashboard.turning & bit != 0)))
            .width(Length::Fill)
            .height(Length::Fill)
        ]
        .into()
    }
    pub(super) fn group<'a>(
        &self,
        title: &'static str,
        body: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let head = container(text(title).font(design::family_medium()).size(15))
            .padding([6, 10])
            .width(Length::Fill)
            .style(design::panel_header);
        container(iced::widget::column![
            head,
            Self::rule(false),
            container(body).width(Length::Fill).padding(12)
        ])
        .style(design::panel)
        .padding(1)
        .into()
    }
}

#[test]
fn turn_is_edge_on_at_midpoint() {
    let now = Instant::now();
    let flip = Reveal(Some(now));
    assert_eq!(flip.remaining(now), 0.);
    assert!(flip.remaining(now + std::time::Duration::from_millis(110)) > 0.999);
    assert_eq!(
        flip.remaining(now + std::time::Duration::from_millis(220)),
        0.
    );
}
