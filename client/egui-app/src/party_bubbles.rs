//! Where listeners sit in the titlebar's party pill (design/party-bubbles-prototype.html): the host in the middle, guests
//! as bubbles either side. Each side has one fixed layout per guest count, so nobody ever crosses over.

/// [distance out from the host, y from the pill's centre line, diameter]. Neighbours overlap a little.
type Seat = [f32; 3];

pub const HOST: Seat = [0., 0., 26.];
const RIGHT: [&[Seat]; 4] = [
    &[[21., 2.5, 18.]],
    &[[19., 6.5, 15.], [19.5, -6.5, 15.]],
    &[[19., 6.5, 15.], [19., -6.5, 15.], [32., 1., 16.]],
    &[[19., 6.5, 14.5], [19., -6.5, 14.5], [31.5, 5., 14.], [30.5, -7., 13.]],
];
const LEFT: [&[Seat]; 4] = [
    &[[21., -2., 18.]],
    &[[19., -6., 15.5], [18.5, 7., 14.]],
    &[[19., -6.5, 15.], [18.5, 7., 14.], [32., -1.5, 16.]],
    &[[19., -6.5, 15.], [18.5, 7., 14.], [32., -5., 14.5], [31., 7., 13.]],
];
/// The empty "there is room" circle beside a host who is alone, on the side the first guest joins.
pub const SPACE: [f32; 3] = [24., 0., 18.];
/// The pill's radius (it is as tall as the titlebar's buttons), and the least space between a bubble and its edge.
pub const R: f32 = 16.;
const INSET: f32 = 2.;

pub struct Face {
    pub id: String,
    pub name: String,
    pub avatar: String,
    /// New for every arrival, so someone rejoining does not animate from their old spot.
    pub serial: u32,
    /// -1 left, 0 centre, 1 right.
    side: i8,
    /// [x from the host, y, diameter] to be at; kept while a leaver fades out.
    pub at: [f32; 3],
    pub gone: bool,
    /// Not drawn yet.
    pub fresh: bool,
}

fn layout(side: i8, n: usize) -> &'static [Seat] {
    let all = if side < 0 { &LEFT } else { &RIGHT };
    all[n.clamp(1, all.len()) - 1]
}

fn placed(side: i8, [x, y, d]: Seat) -> [f32; 3] {
    [x * side as f32, y, d]
}

/// The order of `from` (positions) over the first seats of `to` that moves them least in total.
fn reseat(from: &[[f32; 2]], to: &[Seat]) -> Vec<usize> {
    fn go(from: &[[f32; 2]], to: &[Seat], order: &mut Vec<usize>, cost: f32, best: &mut (f32, Vec<usize>)) {
        if cost >= best.0 {
            return;
        }
        if order.len() == from.len() {
            *best = (cost, order.clone());
            return;
        }
        let s = to[order.len().min(to.len() - 1)];
        for i in 0..from.len() {
            if !order.contains(&i) {
                order.push(i);
                go(from, to, order, cost + (from[i][0] - s[0]).hypot(from[i][1] - s[1]), best);
                order.pop();
            }
        }
    }
    let mut best = (f32::INFINITY, vec![]);
    go(from, to, &mut vec![], 0., &mut best);
    best.1
}

/// Brings `faces` in line with who is here now: (id, name, picture). Within a side, `faces` order is seat order.
pub fn sync(faces: &mut Vec<Face>, serial: &mut u32, live: &[(String, String, String)], host: &str) {
    // Without the host (reconnecting), whoever held the middle keeps it.
    let centre = live.iter().find(|l| l.0 == host)
        .or_else(|| live.iter().find(|l| faces.iter().any(|f| !f.gone && f.side == 0 && f.id == l.0)))
        .or_else(|| live.first())
        .map(|l| l.0.clone());
    let mut left_a_gap = [false; 2];
    for f in faces.iter_mut().filter(|f| !f.gone) {
        let here = live.iter().any(|l| l.0 == f.id);
        let moves = here && (f.side == 0) != (centre.as_ref() == Some(&f.id));
        if (!here || moves) && f.side != 0 {
            left_a_gap[(f.side > 0) as usize] = true;
        }
        f.gone = !here;
    }
    // Anyone arriving, or swapping between the middle and a side, is taken out and seated again below.
    let mut arriving = vec![];
    for l in live {
        let middle = centre.as_ref() == Some(&l.0);
        match faces.iter().position(|f| f.id == l.0) {
            Some(i) if !faces[i].gone && (faces[i].side == 0) == middle => (faces[i].name, faces[i].avatar) = (l.1.clone(), l.2.clone()),
            found => {
                let old = found.map(|i| faces.remove(i));
                let kept = old.filter(|f| !f.gone);
                *serial += kept.is_none() as u32;
                arriving.push((Face {
                    id: l.0.clone(),
                    name: l.1.clone(),
                    avatar: l.2.clone(),
                    serial: kept.as_ref().map_or(*serial, |f| f.serial),
                    side: 0,
                    at: kept.as_ref().map_or(HOST, |f| f.at),
                    gone: false,
                    fresh: kept.as_ref().is_none_or(|f| f.fresh),
                }, middle));
            }
        }
    }
    for side in [-1i8, 1] {
        if !left_a_gap[(side > 0) as usize] {
            continue;
        }
        let idx: Vec<usize> = (0..faces.len()).filter(|&i| !faces[i].gone && faces[i].side == side).collect();
        if idx.is_empty() {
            continue;
        }
        let from: Vec<[f32; 2]> = idx.iter().map(|&i| [faces[i].at[0].abs(), faces[i].at[1]]).collect();
        let order = reseat(&from, layout(side, idx.len()));
        let mut taken: Vec<Option<Face>> = idx.iter().rev().map(|&i| Some(faces.remove(i))).collect();
        taken.reverse();
        faces.extend(order.into_iter().filter_map(|i| taken[i].take()));
    }
    let count = |faces: &[Face], side: i8| faces.iter().filter(|f| !f.gone && f.side == side).count();
    for (mut f, middle) in arriving {
        let fresh_side = if count(faces, -1) < count(faces, 1) { -1 } else { 1 };
        f.side = if middle { 0 } else { fresh_side };
        faces.push(f);
    }
    for side in [-1i8, 0, 1] {
        let n = count(faces, side);
        for (slot, f) in faces.iter_mut().filter(|f| !f.gone && f.side == side).enumerate() {
            let seats = if side == 0 { std::slice::from_ref(&HOST) } else { layout(side, n) };
            f.at = placed(if side == 0 { 1 } else { side }, seats[slot.min(seats.len() - 1)]);
        }
    }
}

/// The shortest rounded pill that holds every circle with room to spare, ends included: (left edge from the host, width).
pub fn capsule(circles: impl Iterator<Item = [f32; 3]>) -> (f32, f32) {
    let (mut a, mut b) = (f32::INFINITY, f32::NEG_INFINITY); // centres of the left and right end caps
    for [x, y, d] in circles {
        let reach = ((R - INSET - d / 2.).powi(2) - y * y).max(0.).sqrt();
        (a, b) = (a.min(x + reach), b.max(x - reach));
    }
    if !a.is_finite() {
        return (-R, 2. * R);
    }
    if a > b {
        a = (a + b) / 2.;
        b = a;
    }
    (a - R, b - a + 2. * R)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn people(ids: &[usize]) -> Vec<(String, String, String)> {
        ids.iter().map(|i| (i.to_string(), String::new(), String::new())).collect()
    }

    #[test]
    fn every_pair_of_sides_overlaps_only_a_little() {
        for l in 0..=4 {
            for r in 0..=(7 - l).min(4) {
                let mut c = vec![placed(1, HOST)];
                for (side, n) in [(-1, l), (1, r)] {
                    if n > 0 {
                        c.extend(layout(side, n).iter().map(|&s| placed(side, s)));
                    }
                }
                for (i, a) in c.iter().enumerate() {
                    assert!(a[1].abs() + a[2] / 2. <= R - INSET + 0.01);
                    for b in &c[i + 1..] {
                        let bite = (a[2] + b[2]) / 2. - (a[0] - b[0]).hypot(a[1] - b[1]);
                        assert!(bite < 3.5, "{l}/{r}: {bite}");
                    }
                }
            }
        }
    }

    #[test]
    fn nobody_changes_sides_as_people_come_and_go() {
        let (mut faces, mut serial) = (vec![], 0);
        let mut here: Vec<usize> = vec![0];
        let mut sides = std::collections::HashMap::new();
        // A fixed pseudo-random walk of joins and leaves; person 0 hosts throughout.
        let mut n = 7usize;
        for _ in 0..500 {
            n = (n * 75 + 74) % 65537;
            let who = 1 + n % 7;
            match here.iter().position(|&p| p == who) {
                Some(i) => drop(here.remove(i)),
                None => here.push(who),
            }
            sync(&mut faces, &mut serial, &people(&here), "0");
            faces.retain(|f: &Face| !f.gone);
            sides.retain(|id: &String, _| faces.iter().any(|f| f.id == *id));
            assert_eq!(faces.len(), here.len());
            for f in &faces {
                assert_eq!(*sides.entry(f.id.clone()).or_insert(f.side), f.side);
                assert_eq!(f.side == 0, f.id == "0");
            }
            for side in [-1, 1] {
                assert!(faces.iter().filter(|f| f.side == side).count() <= 4);
            }
        }
    }

    #[test]
    fn a_new_host_takes_the_middle() {
        let (mut faces, mut serial) = (vec![], 0);
        sync(&mut faces, &mut serial, &people(&[0, 1, 2]), "0");
        sync(&mut faces, &mut serial, &people(&[0, 1, 2]), "1");
        assert_eq!(faces.iter().find(|f| f.id == "1").unwrap().at[0], 0.);
        assert!(faces.iter().find(|f| f.id == "0").unwrap().at[0] != 0.);
        assert_eq!(serial, 3);
    }
}
