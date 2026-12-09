{-# LANGUAGE LambdaCase #-}
{-# LANGUAGE TupleSections #-}
module Misc where

import qualified Data.Set as Set
import Data.Function ((&))

describe :: Maybe Int -> String
describe = \case
  Nothing -> "none"
  Just 0 -> "zero"
  Just n -> "some " ++ show n

tagAll :: a -> [b] -> [(a, b)]
tagAll a = map (a,)

uniq :: Ord a => [a] -> [a]
uniq = Set.toList . Set.fromList

process :: [Int] -> Int
process xs = xs
  & filter (> 0)
  & map (* 2)
  & sum

hexes :: [Int]
hexes = [0xFF, 0o17, 0b101, 1_000_000]

floats :: [Double]
floats = [1.5, 2.0e10, 3.25e-2]

ifChain :: Int -> String
ifChain n =
  if n < 0
    then "neg"
    else if n == 0
      then "zero"
      else "pos"

unitAndTuples :: ((), (Int, Char), [Bool])
unitAndTuples = ((), (1, 'x'), [True, False])
