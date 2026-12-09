{-# LANGUAGE GADTs #-}
{-# LANGUAGE KindSignatures #-}
{-# LANGUAGE RankNTypes #-}
module Typed where

import Data.Kind (Type)

data Expr :: Type -> Type where
  IntE  :: Int -> Expr Int
  BoolE :: Bool -> Expr Bool
  Add   :: Expr Int -> Expr Int -> Expr Int
  If    :: Expr Bool -> Expr a -> Expr a -> Expr a

eval :: Expr a -> a
eval (IntE n) = n
eval (BoolE b) = b
eval (Add a b) = eval a + eval b
eval (If c t e) = if eval c then eval t else eval e

type family Elem c where
  Elem [e] = e

applyAll :: (forall x. [x] -> [x]) -> ([Int], String) -> ([Int], String)
applyAll f (a, b) = (f a, f b)

newtype Identity a = Identity { runIdentity :: a }
  deriving (Show)

class Monoid' a where
  mempty' :: a
  mappend' :: a -> a -> a

instance Monoid' [b] where
  mempty' = []
  mappend' = (++)
