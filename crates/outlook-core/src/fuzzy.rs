/// Result of fuzzy matching a query against a candidate string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyMatch {
    /// Higher score is a better match.
    pub score: i64,
    /// Matched character positions (char indices in the candidate string, sorted ascending).
    pub indices: Vec<usize>,
}

/// Fast case-insensitive subsequence fuzzy matcher suitable for ranking 10,000+ items.
///
/// Multi-word queries split on ASCII whitespace; every token must match the candidate.
/// Rewards exact matches, prefixes, contiguous runs, word boundaries (`.`, `@`, `_`, `-`, `/`, space),
/// and penalizes scattered gaps and overly long candidates.
pub fn fuzzy_match(query: &str, candidate: &str) -> Option<FuzzyMatch> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            indices: Vec::new(),
        });
    }

    let cand_chars: Vec<char> = candidate.chars().collect();
    if cand_chars.is_empty() {
        return None;
    }
    let cand_lower: Vec<char> = cand_chars.iter().map(|c| c.to_ascii_lowercase()).collect();

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() == 1 {
        return score_single_token(tokens[0], &cand_lower);
    }

    let mut total_score = 0i64;
    let mut all_indices = Vec::new();
    for tok in tokens {
        let m = score_single_token(tok, &cand_lower)?;
        total_score += m.score;
        all_indices.extend(m.indices);
    }
    all_indices.sort_unstable();
    all_indices.dedup();
    Some(FuzzyMatch {
        score: total_score,
        indices: all_indices,
    })
}

fn score_single_token(token: &str, cand_lower: &[char]) -> Option<FuzzyMatch> {
    let query_lower: Vec<char> = token.chars().map(|c| c.to_ascii_lowercase()).collect();
    if query_lower.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            indices: Vec::new(),
        });
    }
    if query_lower.len() > cand_lower.len() {
        return None;
    }

    // Fast exact / prefix / contiguous substring check first (prefer tightest contiguous match).
    if cand_lower == query_lower.as_slice() {
        return Some(FuzzyMatch {
            score: 1_000 + (query_lower.len() as i64 * 20),
            indices: (0..query_lower.len()).collect(),
        });
    }

    if cand_lower.starts_with(query_lower.as_slice()) {
        let len_penalty = (cand_lower.len() - query_lower.len()) as i64;
        return Some(FuzzyMatch {
            score: 700 + (query_lower.len() as i64 * 20) - len_penalty,
            indices: (0..query_lower.len()).collect(),
        });
    }

    // Best contiguous substring match (preferring word boundary starts).
    if let Some(sub_pos) = find_best_substring(&query_lower, cand_lower) {
        let boundary_bonus = if is_word_boundary(cand_lower, sub_pos) {
            120
        } else {
            0
        };
        let pos_penalty = (sub_pos as i64) * 2;
        let len_penalty = (cand_lower.len() - query_lower.len()) as i64;
        return Some(FuzzyMatch {
            score: 420 + boundary_bonus + (query_lower.len() as i64 * 18)
                - pos_penalty
                - len_penalty,
            indices: (sub_pos..sub_pos + query_lower.len()).collect(),
        });
    }

    // General subsequence match preferring word boundaries and consecutive runs.
    let mut indices = Vec::with_capacity(query_lower.len());
    let mut qi = 0usize;
    for (ci, &c) in cand_lower.iter().enumerate() {
        if c == query_lower[qi] {
            indices.push(ci);
            qi += 1;
            if qi == query_lower.len() {
                break;
            }
        }
    }
    if qi != query_lower.len() {
        return None;
    }

    // Refine: try starting each matched char at a word boundary if available later while still completing.
    refine_to_boundaries(&query_lower, cand_lower, &mut indices);

    let mut score = 100i64;
    let mut prev: Option<usize> = None;
    for &idx in &indices {
        score += 10;
        if is_word_boundary(cand_lower, idx) {
            score += 28;
        }
        if let Some(p) = prev {
            if idx == p + 1 {
                score += 20;
            } else {
                let gap = (idx - p - 1) as i64;
                score -= gap.min(12) * 3;
            }
        } else {
            score -= (idx as i64).min(20) * 2;
        }
        prev = Some(idx);
    }
    score -= (cand_lower.len() - query_lower.len()) as i64;

    Some(FuzzyMatch { score, indices })
}

fn find_best_substring(needle: &[char], haystack: &[char]) -> Option<usize> {
    let n = needle.len();
    if n == 0 || n > haystack.len() {
        return None;
    }
    let mut first_hit = None;
    for start in 0..=(haystack.len() - n) {
        if &haystack[start..start + n] == needle {
            if is_word_boundary(haystack, start) {
                return Some(start);
            }
            if first_hit.is_none() {
                first_hit = Some(start);
            }
        }
    }
    first_hit
}

fn refine_to_boundaries(query: &[char], cand: &[char], indices: &mut [usize]) {
    let qlen = query.len();
    for i in 0..qlen {
        let cur = indices[i];
        if is_word_boundary(cand, cur) {
            continue;
        }
        let max_pos = if i + 1 < qlen {
            indices[i + 1]
        } else {
            cand.len()
        };
        for pos in (cur + 1)..max_pos {
            if cand[pos] == query[i] && is_word_boundary(cand, pos) {
                indices[i] = pos;
                break;
            }
        }
    }
}

fn is_word_boundary(chars: &[char], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    matches!(
        chars[idx - 1],
        ' ' | '.' | '@' | '_' | '-' | '/' | '+' | ':' | '(' | '['
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_exact_above_prefix_above_word_boundary_above_scattered() {
        let exact = fuzzy_match("inbox", "Inbox").expect("exact");
        let prefix = fuzzy_match("inbox", "Inbox Archive").expect("prefix");
        let boundary = fuzzy_match("inbox", "Unified Inbox").expect("boundary");
        let scattered = fuzzy_match("inbox", "i_n_b_o_x_folder").expect("scattered");

        assert!(exact.score > prefix.score);
        assert!(prefix.score > boundary.score);
        assert!(boundary.score > scattered.score);
    }

    #[test]
    fn supports_multi_token_and_email_boundaries() {
        let m1 = fuzzy_match("alex out", "alex.chen@outlook.com").expect("match");
        let m2 = fuzzy_match("alex gmail", "alex.chen@outlook.com");
        assert!(m2.is_none());
        assert!(!m1.indices.is_empty());

        let ac = fuzzy_match("ac", "alex.chen@outlook.com").expect("initials");
        assert_eq!(ac.indices, vec![0, 5]);
    }

    #[test]
    fn empty_query_matches_everything_and_unicode_is_safe() {
        let empty = fuzzy_match("   ", "anything").expect("empty");
        assert_eq!(empty.score, 0);
        assert!(empty.indices.is_empty());

        let vn = fuzzy_match("hộp", "Hộp thư đến").expect("unicode");
        assert!(!vn.indices.is_empty());
    }

    #[test]
    fn ranks_ten_thousand_accounts_accurately() {
        let mut accounts: Vec<String> = (0..10_000)
            .map(|i| format!("user{i:05}@hotmail.com"))
            .collect();
        accounts.push("alex.chen@outlook.com".into());
        accounts.push("alex.wu@outlook.com".into());
        accounts.push("ops.alex.chen@hotmail.com".into());

        let mut scored: Vec<(i64, &str)> = accounts
            .iter()
            .filter_map(|e| fuzzy_match("alex.chen", e).map(|m| (m.score, e.as_str())))
            .collect();
        scored.sort_by_key(|a| std::cmp::Reverse(a.0));

        assert_eq!(scored[0].1, "alex.chen@outlook.com");
        assert_eq!(scored[1].1, "ops.alex.chen@hotmail.com");
    }
}
