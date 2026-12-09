///|
struct AccountId(Int) derive(Eq, Hash, Show)

///|
typealias Balance = Int64

///|
pub struct Account {
  id : AccountId
  owner : String
  mut balance : Balance
  history : Array[Transaction]
}

///|
pub enum Transaction {
  Deposit(Balance)
  Withdraw(Balance)
  Transfer(to~ : AccountId, amount~ : Balance)
} derive(Show)

///|
pub suberror BankError {
  Insufficient(need~ : Balance, have~ : Balance)
  UnknownAccount(AccountId)
} derive(Show)

///|
pub fn Account::open(id : Int, owner : String) -> Account {
  { id: AccountId(id), owner, balance: 0L, history: [] }
}

///|
pub fn Account::deposit(self : Account, amount : Balance) -> Unit {
  self.balance += amount
  self.history.push(Deposit(amount))
}

///|
pub fn Account::withdraw(
  self : Account,
  amount : Balance
) -> Unit raise BankError {
  guard self.balance >= amount else {
    raise Insufficient(need=amount, have=self.balance)
  }
  self.balance -= amount
  self.history.push(Withdraw(amount))
}

///|
pub struct Bank {
  accounts : Map[AccountId, Account]
}

///|
pub fn Bank::find(self : Bank, id : AccountId) -> Account raise BankError {
  match self.accounts.get(id) {
    Some(acc) => acc
    None => raise UnknownAccount(id)
  }
}

///|
pub fn Bank::transfer(
  self : Bank,
  from~ : AccountId,
  to~ : AccountId,
  amount~ : Balance
) -> Unit raise BankError {
  let src = self.find(from)
  let dst = self.find(to)
  src.withdraw(amount)
  dst.deposit(amount)
  src.history.push(Transfer(to~, amount~))
}

///|
test "bank" {
  let a = Account::open(1, "ann")
  let b = Account::open(2, "bob")
  let bank = Bank::{ accounts: Map::from_array([(a.id, a), (b.id, b)]) }
  a.deposit(100L)
  bank.transfer(from=a.id, to=b.id, amount=40L)
  assert_eq(a.balance, 60L)
  assert_eq(b.balance, 40L)
  let r = try? a.withdraw(1000L)
  assert_true(r is Err(Insufficient(..)))
}
