package concurrency

import scala.concurrent.{Future, Promise, ExecutionContext}
import scala.concurrent.duration._

class Worker(id: Int)(implicit ec: ExecutionContext) {
  @volatile private var running = true

  def process(items: Seq[String]): Future[Int] = Future {
    items.count(_.nonEmpty)
  }

  def stop(): Unit = synchronized {
    running = false
  }
}

object Pipeline {
  implicit val ec: ExecutionContext = ExecutionContext.global

  def run(): Future[Int] = {
    val w = new Worker(1)
    val f1 = w.process(Seq("a", "", "b"))
    val f2 = w.process(Seq("c"))
    for {
      a <- f1
      b <- f2
    } yield a + b
  }

  val timeout = 5.seconds
  val p = Promise[String]()
  p.success("done")

  def retry[T](n: Int)(op: => Future[T]): Future[T] =
    op.recoverWith { case _ if n > 0 => retry(n - 1)(op) }
}
