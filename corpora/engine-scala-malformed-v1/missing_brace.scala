class Account(owner: String) {
  private var balance = 0
  def deposit(n: Int): Unit = {
    balance += n
  def report(): String = s"$owner: $balance"
}
