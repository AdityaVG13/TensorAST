module Stats (mean, variance, median, histogram) where

import Data.List (sort, group)

mean :: [Double] -> Double
mean xs = total / count
  where
    total = sum xs
    count = fromIntegral (length xs)

variance :: [Double] -> Double
variance xs = sum (map sq xs) / n
  where
    m = mean xs
    n = fromIntegral (length xs)
    sq x = d * d
      where
        d = x - m

median :: [Double] -> Maybe Double
median [] = Nothing
median xs
  | odd len = Just (sorted !! mid)
  | otherwise = Just ((sorted !! (mid - 1) + sorted !! mid) / 2)
  where
    sorted = sort xs
    len = length xs
    mid = len `div` 2

histogram :: [Int] -> [(Int, Int)]
histogram = map count . group . sort
  where
    count ys = (head ys, length ys)

render :: [(Int, Int)] -> String
render rows = unlines (map line rows)
  where line (k, v) = show k ++ " " ++ replicate v '*'
