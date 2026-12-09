module Shapes where

class Shape a where
  area :: a -> Double
  perimeter :: a -> Double
  describe :: a -> String
  describe x = "shape with area " ++ show (area x)

data Circle = Circle Double

data Rect = Rect Double Double

instance Shape Circle where
  area (Circle r) = pi * r * r
  perimeter (Circle r) = 2 * pi * r

instance Shape Rect where
  area (Rect w h) = w * h
  perimeter (Rect w h) = 2 * (w + h)
  describe r = "rectangle of area " ++ show (area r)

newtype Wrapper a = Wrapper { unwrap :: a }

instance Functor Wrapper where
  fmap f (Wrapper a) = Wrapper (f a)

instance Show a => Show (Wrapper a) where
  show (Wrapper a) = "Wrapper " ++ show a

class (Eq a) => Container f a where
  empty :: f a
  insert :: a -> f a -> f a

largest :: (Shape a, Ord a) => [a] -> Maybe a
largest [] = Nothing
largest xs = Just (maximum xs)
