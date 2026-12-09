module Grades where

grade :: Int -> Char
grade score
  | score >= 90 = 'A'
  | score >= 80 = 'B'
  | score >= 70 = 'C'
  | otherwise = 'F'

bmi :: Double -> Double -> String
bmi weight height
  | value <= underweight = "under"
  | value <= normal = "normal"
  | otherwise = "over"
  where
    value = weight / height ^ 2
    underweight = 18.5
    normal = 25.0

collatz :: Int -> [Int]
collatz 1 = [1]
collatz n
  | even n = n : collatz (n `div` 2)
  | otherwise = n : collatz (3 * n + 1)

classify :: Int -> String
classify n = case compare n 0 of
  LT -> "negative"
  EQ -> "zero"
  GT | n > 100 -> "large"
     | otherwise -> "positive"

safeDiv :: Int -> Int -> Maybe Int
safeDiv _ 0 = Nothing
safeDiv a b = Just (a `div` b)
