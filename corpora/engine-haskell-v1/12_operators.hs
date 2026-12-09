module Vector where

infixl 6 |+|
infixl 7 *|

data V2 = V2 Double Double
  deriving (Show, Eq)

(|+|) :: V2 -> V2 -> V2
V2 a b |+| V2 c d = V2 (a + c) (b + d)

(*|) :: Double -> V2 -> V2
k *| V2 a b = V2 (k * a) (k * b)

dot :: V2 -> V2 -> Double
dot (V2 a b) (V2 c d) = a * c + b * d

norm :: V2 -> Double
norm v = sqrt (v `dot` v)

data NonEmpty a = a :| [a]

toListNE :: NonEmpty a -> [a]
toListNE (x :| xs) = x : xs

pipeline :: [Int] -> Int
pipeline = sum . filter odd . map (* 3)

apply :: [Int] -> [Int]
apply xs = xs >>= \x -> [x, x + 1]

compareLen :: [a] -> [b] -> Ordering
compareLen xs ys = length xs `compare` length ys

sections :: [Int -> Int]
sections = [(+ 1), (2 *), (`div` 2), subtract 3]
