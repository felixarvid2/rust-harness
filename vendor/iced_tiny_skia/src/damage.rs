//! What has to be drawn again. (iced's own, `graphics::damage`, takes all that
//! comes after something new as changed: see README.md.)
use crate::core::Rectangle;

/// What differs between two pictures. Something that has come or gone in the
/// middle of the list does not make what comes after it different.
pub fn list<T>(
    previous: &[T],
    current: &[T],
    bounds: impl Fn(&T) -> Vec<Rectangle>,
    are_equal: impl Fn(&T, &T) -> bool,
) -> Vec<Rectangle> {
    let first = previous
        .iter()
        .zip(current)
        .take_while(|(a, b)| are_equal(a, b))
        .count();
    let (previous, current) = (&previous[first..], &current[first..]);
    let last = previous
        .iter()
        .rev()
        .zip(current.iter().rev())
        .take_while(|(a, b)| are_equal(a, b))
        .count();
    let previous = &previous[..previous.len() - last];
    let current = &current[..current.len() - last];
    let same = previous.len() == current.len();

    let mut damage = Vec::new();

    for i in 0..previous.len().max(current.len()) {
        let (a, b) = (previous.get(i), current.get(i));

        if let (true, Some(a), Some(b)) = (same, a, b)
            && are_equal(a, b)
        {
            continue;
        }

        damage.extend(a.into_iter().chain(b).flat_map(&bounds));
    }

    damage
}

/// Put parts together that are close, so that nothing is drawn twice and what
/// is between them not in vain.
pub fn group(damage: Vec<Rectangle>, bounds: Rectangle) -> Vec<Rectangle> {
    /// A part costs about as much as this many pixels, however small it is.
    const PART: f32 = 8_000.0;
    /// With more than this it takes longer to find out than to draw.
    const MANY: usize = 12;

    let mut parts: Vec<Rectangle> = Vec::new();

    for region in damage {
        let Some(mut region) = region
            .intersection(&bounds)
            .filter(|r| r.width > 0.0 && r.height > 0.0)
        else {
            continue;
        };

        // What it is put together with can reach yet another one.
        while let Some(i) = parts.iter().position(|part| {
            let both = part.union(&region).area();

            part.intersects(&region)
                || both - part.area() - region.area() <= PART
        }) {
            region = parts.swap_remove(i).union(&region);
        }

        parts.push(region);

        if parts.len() > MANY {
            let all = parts.drain(..).reduce(|a, b| a.union(&b));
            parts.extend(all);
        }
    }

    parts
}
