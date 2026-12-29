//! Row heights with fast "how far down is row n" and "which row is at y" (a Fenwick tree).
pub struct Heights {
    rows: Vec<f64>,
    tree: Vec<f64>,
}

impl Heights {
    pub fn new(rows: impl Iterator<Item = f64>) -> Self {
        let rows: Vec<f64> = rows.collect();
        let mut tree = vec![0.0; rows.len() + 1];
        for (i, h) in rows.iter().enumerate() {
            tree[i + 1] += h;
            let parent = (i + 1) + (i + 1).isolate_lowest_one();
            if parent <= rows.len() {
                tree[parent] += tree[i + 1];
            }
        }
        Self { rows, tree }
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn get(&self, row: usize) -> f64 {
        self.rows[row]
    }
    pub fn set(&mut self, row: usize, height: f64) {
        let change = height - self.rows[row];
        self.rows[row] = height;
        let mut i = row + 1;
        while i < self.tree.len() {
            self.tree[i] += change;
            i += i.isolate_lowest_one();
        }
    }
    /// The height of every row above `row`.
    pub fn before(&self, row: usize) -> f64 {
        let (mut i, mut sum) = (row, 0.0);
        while i > 0 {
            sum += self.tree[i];
            i &= i - 1;
        }
        sum
    }
    pub fn total(&self) -> f64 {
        self.before(self.rows.len())
    }
    /// The row drawn at `y`.
    pub fn at(&self, y: f64) -> usize {
        let (mut i, mut left) = (0, y.max(0.0));
        let mut step = self.tree.len().next_power_of_two() / 2;
        while step > 0 {
            if i + step < self.tree.len() && self.tree[i + step] <= left {
                i += step;
                left -= self.tree[i];
            }
            step /= 2;
        }
        i.min(self.rows.len().saturating_sub(1))
    }
}

#[cfg(test)]
mod tests {
    use super::Heights;

    #[test]
    fn finds_rows_as_heights_change() {
        let mut h = Heights::new([10.0, 20.0, 30.0, 40.0, 50.0].into_iter());
        assert_eq!((h.total(), h.before(3)), (150.0, 60.0));
        assert_eq!([0.0, 9.0, 10.0, 59.0, 60.0, 999.0].map(|y| h.at(y)), [0, 0, 1, 2, 3, 4]);
        h.set(0, 100.0);
        assert_eq!((h.total(), h.at(99.0), h.at(100.0)), (240.0, 0, 1));
    }
}
