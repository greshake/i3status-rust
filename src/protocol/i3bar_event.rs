use std::os::unix::io::FromRawFd as _;
use std::rc::Rc;
use std::time::Duration;

use serde::Deserialize;

use futures::StreamExt as _;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt as _, BufReader};

use crate::BoxedStream;
use crate::click::MouseButton;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct I3BarEvent {
    pub id: usize,
    pub instance: Option<String>,
    pub button: MouseButton,
}

fn unprocessed_events_stream(invert_scrolling: bool) -> BoxedStream<I3BarEvent> {
    // Avoid spawning a blocking thread (why doesn't tokio do this too?)
    // This should be safe given that this function is called only once
    let stdin = unsafe { File::from_raw_fd(0) };
    let lines = BufReader::new(stdin).lines();

    futures::stream::unfold(lines, move |mut lines| async move {
        loop {
            // Take only the valid JSON object between curly braces (cut off leading bracket, commas and whitespace)
            let line = lines.next_line().await.ok().flatten()?;
            let line = line.trim_start_matches(|c| c != '{');
            let line = line.trim_end_matches(|c| c != '}');

            if line.is_empty() {
                continue;
            }

            #[derive(Deserialize)]
            struct I3BarEventRaw {
                instance: Option<String>,
                button: MouseButton,
            }

            let event: I3BarEventRaw = match serde_json::from_str(line) {
                Ok(event) => event,
                Err(err) => {
                    eprintln!("Failed to deserialize click event.\nData: {line}\nError: {err}");
                    continue;
                }
            };

            let (id, instance) = match event.instance {
                Some(name) => {
                    let (id, instance) = name.split_once(':').unwrap();
                    let instance = if instance.is_empty() {
                        None
                    } else {
                        Some(instance.to_owned())
                    };
                    (id.parse().unwrap(), instance)
                }
                None => continue,
            };

            use MouseButton::*;
            let button = match (event.button, invert_scrolling) {
                (WheelUp, false) | (WheelDown, true) => WheelUp,
                (WheelUp, true) | (WheelDown, false) => WheelDown,
                (other, _) => other,
            };

            let event = I3BarEvent {
                id,
                instance,
                button,
            };

            break Some((event, lines));
        }
    })
    .boxed_local()
}

pub fn events_stream(
    invert_scrolling: bool,
    double_click_delay: Duration,
    has_double_click: impl Fn(&I3BarEvent) -> bool + 'static,
) -> BoxedStream<I3BarEvent> {
    double_click_events(
        unprocessed_events_stream(invert_scrolling),
        double_click_delay,
        has_double_click,
    )
}

fn double_click_events(
    events: BoxedStream<I3BarEvent>,
    double_click_delay: Duration,
    has_double_click: impl Fn(&I3BarEvent) -> bool + 'static,
) -> BoxedStream<I3BarEvent> {
    let has_double_click = Rc::new(has_double_click);
    futures::stream::unfold((events, None), move |(mut events, pending)| {
        let has_double_click = has_double_click.clone();
        async move {
            if let Some(pending) = pending {
                return Some((pending, (events, None)));
            }

            let mut event = events.next().await?;

            // Handle double clicks (for now only left)
            if event.button == MouseButton::Left
                && !double_click_delay.is_zero()
                && has_double_click(&event)
                && let Ok(new_event) = tokio::time::timeout(double_click_delay, events.next()).await
            {
                let new_event = new_event?;
                if event == new_event {
                    event.button = MouseButton::DoubleLeft;
                } else {
                    return Some((event, (events, Some(new_event))));
                }
            }

            Some((event, (events, None)))
        }
    })
    .fuse()
    .boxed_local()
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::stream;

    fn event(id: usize, button: MouseButton) -> I3BarEvent {
        I3BarEvent {
            id,
            instance: None,
            button,
        }
    }

    #[tokio::test]
    async fn does_not_pair_clicks_without_double_click_handler() {
        let events =
            stream::iter([event(0, MouseButton::Left), event(0, MouseButton::Left)]).boxed_local();
        let mut events = double_click_events(events, Duration::from_millis(50), |_| false);

        assert_eq!(events.next().await.unwrap().button, MouseButton::Left);
        assert_eq!(events.next().await.unwrap().button, MouseButton::Left);
    }

    #[tokio::test]
    async fn pairs_clicks_for_configured_double_click_handler() {
        let events =
            stream::iter([event(1, MouseButton::Left), event(1, MouseButton::Left)]).boxed_local();
        let mut events =
            double_click_events(events, Duration::from_millis(50), |event| event.id == 1);

        assert_eq!(events.next().await.unwrap().button, MouseButton::DoubleLeft);
        assert!(events.next().await.is_none());
    }

    #[tokio::test]
    async fn does_not_delay_clicks_without_double_click_handler() {
        let events = stream::iter([event(0, MouseButton::Left)])
            .chain(stream::pending())
            .boxed_local();
        let mut events = double_click_events(events, Duration::from_secs(1), |event| event.id == 1);

        let event = tokio::time::timeout(Duration::from_millis(100), events.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.button, MouseButton::Left);
    }
}
