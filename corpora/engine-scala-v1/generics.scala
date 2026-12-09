package generics

trait Functor[F[_]] {
  def map[A, B](fa: F[A])(f: A => B): F[B]
}

trait Monad[F[_]] extends Functor[F] {
  def pure[A](a: A): F[A]
  def flatMap[A, B](fa: F[A])(f: A => F[B]): F[B]
  def map[A, B](fa: F[A])(f: A => B): F[B] = flatMap(fa)(a => pure(f(a)))
}

object Instances {
  implicit val optionMonad: Monad[Option] = new Monad[Option] {
    def pure[A](a: A): Option[A] = Some(a)
    def flatMap[A, B](fa: Option[A])(f: A => Option[B]): Option[B] = fa.flatMap(f)
  }

  def sequence[A](xs: List[Option[A]]): Option[List[A]] =
    xs.foldRight(Option(List.empty[A])) { (x, acc) =>
      for {
        a <- x
        as <- acc
      } yield a :: as
    }

  def maxOf[T <: Comparable[T]](a: T, b: T): T = if (a.compareTo(b) > 0) a else b

  type Pair[A] = (A, A)
  def swap[A](p: Pair[A]): Pair[A] = (p._2, p._1)
}
