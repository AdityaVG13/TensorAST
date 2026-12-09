module Eval where

data Expr
  = Lit Int
  | Add Expr Expr
  | Mul Expr Expr
  | Neg Expr
  | Var String
  | Let String Expr Expr

type Env = [(String, Int)]

eval :: Env -> Expr -> Maybe Int
eval _ (Lit n) = Just n
eval env (Add a b) = (+) <$> eval env a <*> eval env b
eval env (Mul a b) = do
  x <- eval env a
  y <- eval env b
  return (x * y)
eval env (Neg e) = negate <$> eval env e
eval env (Var v) = lookup v env
eval env (Let v e body) =
  let value = eval env e
  in case value of
       Nothing -> Nothing
       Just n -> eval ((v, n) : env) body

simplify :: Expr -> Expr
simplify expr = case expr of
  Add (Lit 0) e -> simplify e
  Add e (Lit 0) -> simplify e
  Mul (Lit 1) e -> simplify e
  Mul e (Lit 1) -> simplify e
  Neg (Neg e) -> simplify e
  _ -> expr

pretty :: Expr -> String
pretty (Lit n) = show n
pretty (Add a b) = "(" ++ pretty a ++ " + " ++ pretty b ++ ")"
pretty (Mul a b) = pretty a ++ " * " ++ pretty b
pretty (Neg e) = "-" ++ pretty e
pretty (Var v) = v
pretty (Let v e b) = "let " ++ v ++ " = " ++ pretty e ++ " in " ++ pretty b
