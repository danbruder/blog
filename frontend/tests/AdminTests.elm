module AdminTests exposing (suite)

import Admin.Analytics as Analytics
import Admin.Post as Post
import Expect
import Games.Snake as Snake
import Test exposing (Test, describe, test)
import Ui


suite : Test
suite =
    describe "admin and games"
        [ test "query string round-trips filters" <|
            \_ ->
                let
                    f =
                        { range = "30d", referrer = "news.ycombinator", path = "/blog/a b", country = "CA" }
                in
                Analytics.parseQuery (Analytics.toQuery f) |> Expect.equal f
        , test "unknown range falls back to 7 days" <|
            \_ -> (Analytics.parseQuery "?range=nope").range |> Expect.equal "7d"
        , test "default filters make an empty query" <|
            \_ -> Analytics.toQuery (Analytics.parseQuery "") |> Expect.equal ""
        , test "durations" <|
            \_ ->
                [ Analytics.formatDuration Nothing, Analytics.formatDuration (Just 125.4) ]
                    |> Expect.equal [ "--", "2m 5s" ]
        , test "trend bars keep a sliver for small buckets" <|
            \_ -> [ Analytics.trendBarPct 0 100, Analytics.trendBarPct 1 100, Analytics.trendBarPct 50 100 ] |> Expect.equal [ 0, 6, 50 ]
        , test "trend labels" <|
            \_ ->
                -- 2026-01-05T15:00:00Z
                [ Analytics.trendLabel "24h" 1767625200, Analytics.trendLabel "7d" 1767625200, Analytics.trendLabel "all" 1767625200 ]
                    |> Expect.equal [ "3pm", "Jan 5", "Jan 2026" ]
        , test "map projection corners" <|
            \_ -> [ Analytics.project 83 -180, Analytics.project -58 180 ] |> Expect.equal [ ( 0, 0 ), ( 720, 360 ) ]
        , test "bubbles scale by area" <|
            \_ -> [ Analytics.bubbleRadius 0 0, Analytics.bubbleRadius 100 100 ] |> Expect.equal [ 3, 20 ]
        , test "flags" <|
            \_ -> [ Ui.flag "CA", Ui.flag "Unknown" ] |> Expect.equal [ "🇨🇦", "🏳️" ]
        , test "long dates" <|
            \_ -> Post.longDate "2026-01-02" |> Expect.equal "January 2, 2026"
        , test "snake keys" <|
            \_ -> List.map Snake.dirForKey [ "ArrowUp", "a", "D", "x" ] |> Expect.equal [ Just "up", Just "left", Just "right", Nothing ]
        , test "fruit is fixed per cell" <|
            \_ -> Snake.fruit ( 3, 4 ) |> Expect.equal (Snake.fruit ( 3, 4 ))
        ]
