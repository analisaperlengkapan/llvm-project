use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt::Write;

#[derive(Debug, Clone, PartialEq)]
enum Token { Num(f64), Ident(String), Op(char), LParen, RParen }

fn lex(src: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let chars: Vec<char> = src.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') { i += 1; }
            out.push(Token::Num(chars[start..i].iter().collect::<String>().parse().unwrap_or(0.0)));
            continue;
        }
        if c.is_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_alphanumeric() { i += 1; }
            out.push(Token::Ident(chars[start..i].iter().collect()));
            continue;
        }
        match c { '(' => out.push(Token::LParen), ')' => out.push(Token::RParen), ' ' => {}, _ => out.push(Token::Op(c)) }
        i += 1;
    }
    out
}

struct Graph<T> { edges: HashMap<T, Vec<T>> }
impl<T: std::hash::Hash + Eq + Clone + Ord + std::fmt::Debug> Graph<T> {
    fn new() -> Self { Graph { edges: HashMap::new() } }
    fn add(&mut self, a: T, b: T) { self.edges.entry(a).or_default().push(b); }
    fn bfs(&self, start: T) -> Vec<T> {
        let mut seen = HashSet::new();
        let mut q = VecDeque::new();
        let mut order = Vec::new();
        q.push_back(start.clone()); seen.insert(start);
        while let Some(n) = q.pop_front() {
            order.push(n.clone());
            if let Some(next) = self.edges.get(&n) {
                let mut next = next.clone(); next.sort();
                for m in next { if seen.insert(m.clone()) { q.push_back(m); } }
            }
        }
        order
    }
}

fn stats<I: Iterator<Item = f64> + Clone>(it: I) -> (f64, f64, f64) {
    let n = it.clone().count() as f64;
    let mean = it.clone().sum::<f64>() / n;
    let var = it.clone().map(|x| (x - mean).powi(2)).sum::<f64>() / n;
    let max = it.fold(f64::MIN, f64::max);
    (mean, var.sqrt(), max)
}

fn main() {
    let toks = lex("foo + 3.5 * (bar - 2) / baz12");
    let mut words: BTreeMap<String, usize> = BTreeMap::new();
    for t in &toks { if let Token::Ident(s) = t { *words.entry(s.clone()).or_insert(0) += 1; } }
    let mut g = Graph::new();
    for i in 0..50u32 { g.add(i, (i * 7) % 50); g.add(i, (i * 3 + 1) % 50); }
    let order = g.bfs(0);
    let mut g2: Graph<String> = Graph::new();
    for (k, v) in &words { g2.add(k.clone(), format!("{k}{v}")); }
    let (m, s, x) = stats(order.iter().map(|&v| v as f64));
    let mut report = String::new();
    writeln!(report, "{:?} {:?} {:?} {m:.2} {s:.2} {x}", toks, words, &order[..5]).unwrap();
    let mut v: Vec<(String, u64)> = words.into_iter().map(|(k, c)| (k, c as u64)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let set: HashSet<u64> = v.iter().map(|p| p.1).collect();
    println!("{report}{:?} {} {:?}", v, set.len(), g2.bfs("foo".into()));
}
