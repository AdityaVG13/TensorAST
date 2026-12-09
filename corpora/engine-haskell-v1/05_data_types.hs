{-# LANGUAGE DeriveFunctor #-}
module Tree
  ( Tree (..)
  , insert
  , member
  , toList
  ) where

-- | A binary search tree.
data Tree a
  = Leaf
  | Node (Tree a) a (Tree a)
  deriving (Show, Functor)

data Color = Red | Green | Blue
  deriving (Eq, Ord, Enum, Bounded, Show)

data Person = Person
  { name :: String
  , age  :: !Int
  }

insert :: Ord a => a -> Tree a -> Tree a
insert x Leaf = Node Leaf x Leaf
insert x t@(Node l v r)
  | x < v = Node (insert x l) v r
  | x > v = Node l v (insert x r)
  | otherwise = t

member :: Ord a => a -> Tree a -> Bool
member _ Leaf = False
member x (Node l v r) = case compare x v of
  LT -> member x l
  GT -> member x r
  EQ -> True

toList :: Tree a -> [a]
toList Leaf = []
toList (Node l v r) = toList l ++ [v] ++ toList r

depth :: Tree a -> Int
depth Leaf = 0
depth (Node l _ r) = 1 + max (depth l) (depth r)
