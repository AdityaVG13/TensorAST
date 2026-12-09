module Records where

import Data.List (intercalate)

data Employee = Employee
  { empName   :: String
  , empSalary :: Int
  , empDept   :: Department
  } deriving (Show)

data Department = Engineering | Sales | Support
  deriving (Show, Eq)

raise :: Int -> Employee -> Employee
raise pct e = e { empSalary = empSalary e + empSalary e * pct `div` 100 }

newHire :: String -> Employee
newHire n = Employee
  { empName = n
  , empSalary = 50000
  , empDept = Support
  }

byDept :: Department -> [Employee] -> [Employee]
byDept d = filter (\e -> empDept e == d)

payroll :: [Employee] -> Int
payroll = sum . map empSalary

summary :: [Employee] -> String
summary es = intercalate ", " [empName e | e <- es]

transfer :: Department -> Employee -> Employee
transfer d emp@Employee { empDept = old }
  | old == d = emp
  | otherwise = emp { empDept = d }
