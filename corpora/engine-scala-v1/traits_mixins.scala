package mixins

trait Logger {
  protected def log(msg: String): Unit = println(s"[LOG] $msg")
}

trait Timestamped extends Logger {
  override protected def log(msg: String): Unit =
    super.log(s"${System.currentTimeMillis()} $msg")
}

abstract class Service(val name: String) {
  def start(): Unit
  def stop(): Unit = ()
}

class Database(url: String) extends Service("db") with Logger with Timestamped {
  private[this] var connected = false
  def start(): Unit = {
    connected = true
    log(s"connected to $url")
  }
  override def stop(): Unit = {
    connected = false
    log("disconnected")
  }
}

trait Stack[A] { self: Logger =>
  def push(a: A): Unit
  def pop(): Option[A]
}

object Registry {
  private val services = scala.collection.mutable.ListBuffer.empty[Service]
  def register(s: Service): this.type = { services += s; this }
  def all: List[Service] = services.toList
}
