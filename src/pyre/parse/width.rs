//! How long a match of a part of a pattern can be, which limits what a lookbehind may hold.

use super::*;

impl Parser<'_> {
    /// The least and most characters `nodes` can take.
    pub(super) fn width(&self, nodes: &[Node]) -> (u128, u128) {
        let mut total = (0u128, 0u128);
        for node in nodes {
            let (low, high) = match node {
                Node::Literal(_) | Node::Any | Node::Class { .. } => (1, 1),
                Node::At(_) | Node::Look { .. } => (0, 0),
                Node::Group { body, .. } | Node::Atomic(body) => self.width(body),
                Node::Branch(branches) => branches
                    .iter()
                    .map(|b| self.width(b))
                    .fold((MAXWIDTH, 0), |a, b| (a.0.min(b.0), a.1.max(b.1))),
                Node::Repeat { min, max, node, .. } => {
                    let (low, high) = self.width(std::slice::from_ref(node));
                    let most = match max {
                        None if high > 0 => MAXWIDTH,
                        None => 0,
                        Some(max) => high.saturating_mul(u128::from(*max)),
                    };
                    (low.saturating_mul(u128::from(*min)), most)
                }
                Node::Backref(group) => {
                    self.widths.get(*group).copied().flatten().unwrap_or((0, 0))
                }
            };
            total = (total.0.saturating_add(low), total.1.saturating_add(high));
        }
        (total.0.min(MAXWIDTH), total.1.min(MAXWIDTH))
    }

    pub(super) fn check_lookbehind_widths(&self, nodes: &[Node]) -> Result<()> {
        for node in nodes {
            match node {
                Node::Look { behind, body, .. } => {
                    let (low, high) = self.width(body);
                    if *behind && low != high {
                        return Err(Error::plain("look-behind requires fixed-width pattern"));
                    }
                    self.check_lookbehind_widths(body)?;
                }
                Node::Group { body, .. } | Node::Atomic(body) => {
                    self.check_lookbehind_widths(body)?
                }
                Node::Branch(branches) => {
                    for branch in branches {
                        self.check_lookbehind_widths(branch)?;
                    }
                }
                Node::Repeat { node, .. } => {
                    self.check_lookbehind_widths(std::slice::from_ref(node))?
                }
                _ => {}
            }
        }
        Ok(())
    }
}
