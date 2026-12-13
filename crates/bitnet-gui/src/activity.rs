//! Indeterminate activity at the lower edge of a panel header.
use iced::{
    mouse,
    time::{Duration, Instant},
    widget::{canvas, container, stack},
    window, Color, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme,
};

const PERIOD: Duration = Duration::from_millis(1500);
const TRAVEL: Duration = Duration::from_millis(1350);
const HEIGHT: f32 = 2.0;

fn phase(elapsed: Duration) -> Duration {
    Duration::from_nanos((elapsed.as_nanos() % PERIOD.as_nanos()) as u64)
}

fn segment(elapsed: Duration) -> Option<(f32, f32)> {
    let t = phase(elapsed).as_secs_f32() / TRAVEL.as_secs_f32();
    if t >= 1.0 {
        return None;
    }
    // Head decelerates while the tail accelerates. Both meet at the right edge.
    Some((t * t, t * (2.0 - t)))
}

pub fn divider<'a, M: 'a>(header: Element<'a, M>, active: bool, color: Color) -> Element<'a, M> {
    if !active {
        return header;
    }
    let snapshot = super::animation_snapshot();
    let strip = canvas(Strip { color, snapshot })
        .width(Length::Fill)
        .height(HEIGHT);
    stack![header, container(strip).align_bottom(Length::Fill)].into()
}

struct Strip {
    color: Color,
    snapshot: Option<Duration>,
}

#[derive(Default)]
struct Clock {
    start: Option<Instant>,
    elapsed: Duration,
}

impl<M> canvas::Program<M> for Strip {
    type State = Clock;

    fn update(
        &self,
        state: &mut Clock,
        event: &Event,
        _: Rectangle,
        _: mouse::Cursor,
    ) -> Option<canvas::Action<M>> {
        if self.snapshot.is_some() {
            return None;
        }
        let Event::Window(window::Event::RedrawRequested(now)) = *event else {
            return None;
        };
        let start = *state.start.get_or_insert(now);
        state.elapsed = now.saturating_duration_since(start);
        let offset = phase(state.elapsed);
        if offset >= TRAVEL {
            Some(canvas::Action::request_redraw_at(now + (PERIOD - offset)))
        } else {
            Some(canvas::Action::request_redraw())
        }
    }

    fn draw(
        &self,
        state: &Clock,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        frame.fill_rectangle(
            Point::ORIGIN,
            bounds.size(),
            Color {
                a: 0.1,
                ..self.color
            },
        );
        if let Some((tail, head)) = segment(self.snapshot.unwrap_or(state.elapsed)) {
            frame.fill_rectangle(
                Point::new(bounds.width * tail, 0.0),
                Size::new(bounds.width * (head - tail), bounds.height),
                self.color,
            );
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redraw_stops_for_snapshots_and_sleeps_in_gap() {
        let mut state = Clock::default();
        let mut strip = Strip {
            color: Color::WHITE,
            snapshot: None,
        };
        let now = Instant::now();
        let event = |at| Event::Window(window::Event::RedrawRequested(at));
        let update = |strip: &Strip, state: &mut Clock, at| {
            <Strip as canvas::Program<()>>::update(
                strip,
                state,
                &event(at),
                Rectangle::default(),
                mouse::Cursor::Unavailable,
            )
        };
        assert!(update(&strip, &mut state, now).is_some());
        assert!(update(&strip, &mut state, now + TRAVEL).is_some());
        assert_eq!(segment(state.elapsed), None);
        assert!(update(&strip, &mut state, now + PERIOD).is_some());
        assert_eq!(phase(state.elapsed), Duration::ZERO);
        strip.snapshot = Some(TRAVEL);
        assert!(update(&strip, &mut state, now + PERIOD).is_none());
    }

    #[test]
    fn cycle_and_pause() {
        let at = |ms| segment(Duration::from_millis(ms));
        assert_eq!(at(0), Some((0., 0.)));
        assert_eq!(at(675), Some((0.25, 0.75)));
        assert!(at(1349).is_some());
        assert!((1350..1500).all(|ms| at(ms).is_none()));
        assert_eq!(at(1500), at(0));
        assert_eq!(at(1678), at(178));
    }

    #[test]
    fn stays_in_bounds_and_tail_accelerates() {
        let mut prev = (0., 0.);
        for ms in 0..1350 {
            let (tail, head) = segment(Duration::from_millis(ms)).unwrap();
            assert!(tail >= prev.0 && head >= prev.1 && tail <= head && head <= 1.);
            prev = (tail, head);
        }
        let tails: Vec<_> = (0..5)
            .map(|i| segment(Duration::from_millis(i * 300)).unwrap().0)
            .collect();
        assert!(tails.windows(3).all(|p| p[2] - p[1] > p[1] - p[0]));
    }
}
