{- |
Module      : Comments
Description : A file full of comments.
-}
module Comments where

-- A plain line comment.
-- It continues here.

{- A block comment
   {- with a nested one -}
   still inside -}

-- | Haddock for a function.
-- More documentation.
square :: Int -> Int
square x = x * x -- trailing comment

{-# INLINE cube #-}
cube :: Int -> Int
cube x = x * square x

-- * Section heading

data Config = Config
  { verbose :: Bool -- ^ print more
  , depth   :: Int  -- ^ how deep
  }

--------------------------------------------------
-- Separator above

identity :: a -> a
identity a = a {- inline block -}

  -- indented comment
compose :: (b -> c) -> (a -> b) -> a -> c
compose f g = \x -> f (g x)
