// The program that orders the tools' functions (rn_layout.py, ADR-0011). It
// is never measured, and shares no code with rustc_debug.rs, which is.
use std::cell::RefCell;
use std::fmt;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

#[derive(Debug)]
enum ConfigError { Syntax { line: usize, what: &'static str }, Range(i64), Io(std::io::Error) }

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Syntax { line, what } => write!(f, "line {line}: {what}"),
            ConfigError::Range(value) => write!(f, "{value:#x} is out of range"),
            ConfigError::Io(error) => write!(f, "{error}"),
        }
    }
}
impl std::error::Error for ConfigError {}
impl From<std::io::Error> for ConfigError {
    fn from(error: std::io::Error) -> Self { ConfigError::Io(error) }
}

fn parse(text: &str) -> Result<Vec<(&str, i64)>, ConfigError> {
    text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()).map(|(line, l)| {
        let (key, value) = l.split_once('=').ok_or(ConfigError::Syntax { line, what: "no `=`" })?;
        let value: i64 = value.trim().parse().map_err(|_| ConfigError::Syntax { line, what: "not a number" })?;
        if !(-1000..=1000).contains(&value) { return Err(ConfigError::Range(value)); }
        Ok((key.trim(), value))
    }).collect()
}

trait Shape { fn area(&self) -> f32; fn name(&self) -> String { String::from("shape") } }
struct Circle(f32);
struct Rect { w: f32, h: f32 }
impl Shape for Circle { fn area(&self) -> f32 { self.0 * self.0 * std::f32::consts::PI } }
impl Shape for Rect {
    fn area(&self) -> f32 { self.w * self.h }
    fn name(&self) -> String { format!("rect {:>5.1}x{:<5.1}", self.w, self.h) }
}

struct Node { value: i128, parent: RefCell<Weak<Node>>, children: RefCell<Vec<Rc<Node>>> }
impl Drop for Node { fn drop(&mut self) { DROPPED.fetch_add(1, Ordering::Relaxed); } }
static DROPPED: AtomicU32 = AtomicU32::new(0);
static TABLE: [(u8, &str); 4] = [(b'a', "alpha"), (b'b', "beta"), (b'c', "gamma"), (0xff, "end")];
const fn power(base: u64, exp: u32) -> u64 { if exp == 0 { 1 } else { base * power(base, exp - 1) } }
const LIMIT: u64 = power(7, 9);

fn depth(node: &Node) -> usize { node.parent.borrow().upgrade().map_or(0, |p| 1 + depth(&p)) }

struct Matrix<const R: usize, const C: usize>([[f64; C]; R]);
impl<const R: usize, const C: usize> Matrix<R, C> {
    fn times<const K: usize>(&self, other: &Matrix<C, K>) -> Matrix<R, K> {
        let mut out = [[0.0; K]; R];
        for (r, row) in out.iter_mut().enumerate() {
            for (k, cell) in row.iter_mut().enumerate() { for c in 0..C { *cell += self.0[r][c] * other.0[c][k]; } }
        }
        Matrix(out)
    }
}

fn checksum(bytes: &[u8]) -> u32 {
    match bytes {
        [] => 0,
        [one] => u32::from(*one),
        [first, .., last] if first == last => bytes.len() as u32,
        [first, rest @ ..] => u32::from(*first).rotate_left(5) ^ checksum(rest).wrapping_mul(31),
    }
}

fn sum_in_threads(parts: Vec<Vec<u64>>) -> u64 {
    let total = Arc::new(Mutex::new(0u64));
    let (sender, receiver) = mpsc::channel();
    let handles: Vec<_> = parts.into_iter().map(|part| {
        let (total, sender) = (Arc::clone(&total), sender.clone());
        thread::spawn(move || {
            let sum = part.iter().copied().fold(0u64, u64::saturating_add);
            *total.lock().unwrap() += sum % LIMIT;
            sender.send(sum).unwrap();
        })
    }).collect();
    drop(sender);
    for handle in handles { handle.join().unwrap(); }
    receiver.iter().max().unwrap_or_default() + *total.lock().unwrap()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for text in ["width = 12\nheight= -7", "oops", "big = 99999"] {
        match parse(text) { Ok(pairs) => println!("{pairs:?}"), Err(error) => println!("{error} / {error:?}") }
    }
    let mut shapes: Vec<Box<dyn Shape>> = vec![Box::new(Circle(1.5)), Box::new(Rect { w: 2.0, h: 3.25 })];
    shapes.sort_by(|a, b| b.area().total_cmp(&a.area()));
    for shape in &shapes { println!("{} {:e}", shape.name(), shape.area()); }

    let root = Rc::new(Node { value: i128::MAX / 3, parent: RefCell::default(), children: RefCell::default() });
    let leaf = Rc::new(Node { value: -5, parent: RefCell::new(Rc::downgrade(&root)), children: RefCell::default() });
    root.children.borrow_mut().push(Rc::clone(&leaf));
    println!("{} {} {}", depth(&leaf), root.value % leaf.value, root.children.borrow().len());
    drop((root, leaf));

    let product = Matrix([[1.0, 2.0, 0.5], [0.0, -1.0, 4.0]]).times(&Matrix([[1.0], [f64::EPSILON], [8.0]]));
    let names: String = TABLE.iter().take_while(|(k, _)| *k != 0xff).flat_map(|(_, n)| n.chars().rev()).collect();
    println!("{:?} {names} {} {}", product.0, checksum(names.as_bytes()), DROPPED.load(Ordering::SeqCst));
    println!("{}", sum_in_threads((1..5u64).map(|n| (0..n * 100).step_by(3).collect()).collect()));
    let text = std::fs::read_to_string("/nonexistent").map_err(ConfigError::from).unwrap_or_else(|e| e.to_string());
    println!("{}", text.to_uppercase());
    Ok(())
}
