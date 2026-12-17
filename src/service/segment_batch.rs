//! Segment commands that go through Govee's cloud, gathered into fewer
//! requests.
//!
//! Home Assistant sends one command for each segment, so switching a whole
//! ceiling light on arrives as a dozen commands a moment apart. Govee's cloud
//! takes a list of segments in one request, but only one colour (or one
//! brightness) for the whole list. So commands that arrive together are
//! grouped by what they ask for, and each group goes in one request.

use std::collections::HashMap;

/// A colour as red, green and blue
pub type Rgb = (u8, u8, u8);

/// What one command asked of one segment
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentWish {
    pub segment: u32,
    pub rgb: Rgb,
    pub brightness: Option<u8>,
}

/// One cloud request
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SegmentRequest {
    Brightness { segments: Vec<u32>, percent: u8 },
    Colour { segments: Vec<u32>, rgb: Rgb },
}

impl SegmentRequest {
    pub fn segments(&self) -> &[u32] {
        match self {
            Self::Brightness { segments, .. } | Self::Colour { segments, .. } => segments,
        }
    }
}

fn add_to_group<K: PartialEq>(groups: &mut Vec<(K, Vec<u32>)>, key: K, segment: u32) {
    match groups.iter_mut().find(|(existing, _)| *existing == key) {
        Some((_, segments)) => segments.push(segment),
        None => groups.push((key, vec![segment])),
    }
}

/// The requests that carry out `wishes`, in the order they arrived.
///
/// A later command for a segment replaces an earlier one, except that it keeps
/// an earlier brightness if it names none. Brightness goes first, as it does
/// for a single command. A request names at most `limit` segments, and Govee's
/// own limit for brightness may differ from the one for colour.
pub fn plan_requests(
    wishes: &[SegmentWish],
    colour_limit: usize,
    brightness_limit: usize,
) -> Vec<SegmentRequest> {
    let mut order: Vec<u32> = vec![];
    let mut latest: HashMap<u32, (Rgb, Option<u8>)> = HashMap::new();
    for wish in wishes {
        match latest.get_mut(&wish.segment) {
            Some(entry) => {
                entry.0 = wish.rgb;
                if wish.brightness.is_some() {
                    entry.1 = wish.brightness;
                }
            }
            None => {
                order.push(wish.segment);
                latest.insert(wish.segment, (wish.rgb, wish.brightness));
            }
        }
    }

    let mut brightness_groups: Vec<(u8, Vec<u32>)> = vec![];
    let mut colour_groups: Vec<(Rgb, Vec<u32>)> = vec![];
    for segment in order {
        let Some(&(rgb, brightness)) = latest.get(&segment) else {
            continue;
        };
        if let Some(percent) = brightness {
            add_to_group(&mut brightness_groups, percent, segment);
        }
        add_to_group(&mut colour_groups, rgb, segment);
    }

    let mut requests = vec![];
    for (percent, segments) in brightness_groups {
        for chunk in segments.chunks(brightness_limit.max(1)) {
            requests.push(SegmentRequest::Brightness {
                segments: chunk.to_vec(),
                percent,
            });
        }
    }
    for (rgb, segments) in colour_groups {
        for chunk in segments.chunks(colour_limit.max(1)) {
            requests.push(SegmentRequest::Colour {
                segments: chunk.to_vec(),
                rgb,
            });
        }
    }
    requests
}

#[cfg(test)]
mod test {
    use super::*;

    const RED: Rgb = (255, 0, 0);
    const BLUE: Rgb = (0, 0, 255);

    fn wish(segment: u32, rgb: Rgb) -> SegmentWish {
        SegmentWish {
            segment,
            rgb,
            brightness: None,
        }
    }

    fn colour(segments: &[u32], rgb: Rgb) -> SegmentRequest {
        SegmentRequest::Colour {
            segments: segments.to_vec(),
            rgb,
        }
    }

    #[test]
    fn one_colour_for_every_segment_is_one_request() {
        let wishes: Vec<_> = (0..13).map(|segment| wish(segment, RED)).collect();
        let all: Vec<u32> = (0..13).collect();
        assert_eq!(plan_requests(&wishes, 13, 13), vec![colour(&all, RED)]);
    }

    #[test]
    fn a_request_names_no_more_segments_than_govee_allows() {
        let wishes: Vec<_> = (0..13).map(|segment| wish(segment, RED)).collect();
        assert_eq!(
            plan_requests(&wishes, 5, 5),
            vec![
                colour(&[0, 1, 2, 3, 4], RED),
                colour(&[5, 6, 7, 8, 9], RED),
                colour(&[10, 11, 12], RED),
            ]
        );
    }

    #[test]
    fn a_limit_of_one_or_none_sends_each_segment_alone() {
        let wishes = [wish(0, RED), wish(1, RED)];
        let alone = vec![colour(&[0], RED), colour(&[1], RED)];
        assert_eq!(plan_requests(&wishes, 1, 1), alone);
        assert_eq!(plan_requests(&wishes, 0, 0), alone);
    }

    #[test]
    fn different_colours_take_a_request_each_in_the_order_they_came() {
        let wishes = [wish(0, RED), wish(1, BLUE), wish(2, RED), wish(3, BLUE)];
        assert_eq!(
            plan_requests(&wishes, 13, 13),
            vec![colour(&[0, 2], RED), colour(&[1, 3], BLUE)]
        );
    }

    #[test]
    fn brightness_goes_before_colour_and_is_grouped_too() {
        let wishes = [
            SegmentWish {
                segment: 0,
                rgb: RED,
                brightness: Some(50),
            },
            SegmentWish {
                segment: 1,
                rgb: RED,
                brightness: Some(50),
            },
            SegmentWish {
                segment: 2,
                rgb: RED,
                brightness: None,
            },
            SegmentWish {
                segment: 3,
                rgb: RED,
                brightness: Some(80),
            },
        ];
        assert_eq!(
            plan_requests(&wishes, 13, 13),
            vec![
                SegmentRequest::Brightness {
                    segments: vec![0, 1],
                    percent: 50
                },
                SegmentRequest::Brightness {
                    segments: vec![3],
                    percent: 80
                },
                colour(&[0, 1, 2, 3], RED),
            ]
        );
    }

    #[test]
    fn a_later_command_for_a_segment_replaces_the_earlier_one() {
        let wishes = [
            SegmentWish {
                segment: 4,
                rgb: RED,
                brightness: Some(30),
            },
            wish(5, RED),
            // Names no brightness, so the earlier 30 stays
            wish(4, BLUE),
        ];
        assert_eq!(
            plan_requests(&wishes, 13, 13),
            vec![
                SegmentRequest::Brightness {
                    segments: vec![4],
                    percent: 30
                },
                // In the order the segments first came
                colour(&[4], BLUE),
                colour(&[5], RED),
            ]
        );
    }

    #[test]
    fn no_commands_make_no_requests() {
        assert_eq!(plan_requests(&[], 13, 13), vec![]);
    }

    #[test]
    fn every_segment_is_in_a_request_exactly_once() {
        let wishes: Vec<_> = (0..13)
            .map(|segment| wish(segment, if segment % 3 == 0 { RED } else { BLUE }))
            .collect();
        let mut seen: Vec<u32> = plan_requests(&wishes, 4, 4)
            .iter()
            .flat_map(|request| request.segments().to_vec())
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..13).collect::<Vec<_>>());
    }
}
