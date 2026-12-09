///|
/// Dense matrix of doubles, row-major.
struct Matrix {
  rows : Int
  cols : Int
  data : FixedArray[Double]
}

///|
fn Matrix::zeros(rows : Int, cols : Int) -> Matrix {
  { rows, cols, data: FixedArray::make(rows * cols, 0.0) }
}

///|
fn Matrix::identity(n : Int) -> Matrix {
  let m = Matrix::zeros(n, n)
  for i in 0..<n {
    m.set(i, i, 1.0)
  }
  m
}

///|
fn Matrix::get(self : Matrix, i : Int, j : Int) -> Double {
  self.data[i * self.cols + j]
}

///|
fn Matrix::set(self : Matrix, i : Int, j : Int, v : Double) -> Unit {
  self.data[i * self.cols + j] = v
}

///|
fn Matrix::mul(self : Matrix, other : Matrix) -> Matrix {
  if self.cols != other.rows {
    abort("dimension mismatch")
  }
  let out = Matrix::zeros(self.rows, other.cols)
  for i in 0..<self.rows {
    for j in 0..<other.cols {
      let mut acc = 0.0
      for k in 0..<self.cols {
        acc += self.get(i, k) * other.get(k, j)
      }
      out.set(i, j, acc)
    }
  }
  out
}

///|
fn Matrix::transpose(self : Matrix) -> Matrix {
  let t = Matrix::zeros(self.cols, self.rows)
  for i in 0..<self.rows {
    for j in 0..<self.cols {
      t.set(j, i, self.get(i, j))
    }
  }
  t
}

///|
fn Matrix::trace(self : Matrix) -> Double {
  let n = if self.rows < self.cols { self.rows } else { self.cols }
  let mut s = 0.0
  for i in 0..<n {
    s += self.get(i, i)
  }
  s
}

///|
impl Show for Matrix with output(self, logger) {
  for i in 0..<self.rows {
    let row = []
    for j in 0..<self.cols {
      row.push(self.get(i, j).to_string())
    }
    logger.write_string(row.join(" "))
    logger.write_char('\n')
  }
}

///|
test "matrix" {
  let id = Matrix::identity(3)
  assert_eq(id.trace(), 3.0)
  let m = Matrix::zeros(2, 3)
  m.set(0, 1, 2.5)
  m.set(1, 2, -1.0)
  let p = m.mul(m.transpose())
  assert_eq(p.get(0, 0), 6.25)
  assert_eq(p.get(1, 1), 1.0)
}
