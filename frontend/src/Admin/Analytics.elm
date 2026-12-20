module Admin.Analytics exposing (Filters, Model, Msg, bubbleRadius, formatDuration, init, parseQuery, project, toQuery, trendBarPct, trendLabel, update, view)

{-| The analytics dashboard: the same report, filters and layout as the
LiveView it replaces. Filters live in the query string, so a filtered
view can be bookmarked.
-}

import Admin.Centroids exposing (centroids)
import Api
import Dict
import Html exposing (Html, button, div, h2, input, label, option, section, select, span, text)
import Html.Attributes as A exposing (class, style, type_, value)
import Html.Events exposing (onClick, onInput)
import Json.Decode as D
import Json.Encode as E
import Ports
import Process
import Svg
import Svg.Attributes as SA
import Svg.Events
import Task
import Time
import Ui
import Url


type alias Filters =
    { range : String, referrer : String, path : String, country : String }


type alias Summary =
    { views : Int, sessions : Int, avgDuration : Maybe Float }


type alias TopPath =
    { path : String, views : Int, sessions : Int, avgDuration : Maybe Float }


type alias Count =
    { key : String, n : Int }


type alias Import =
    { done : Bool, importedAt : Maybe String, rows : Maybe Int, error : Maybe String }


type alias Report =
    { range : String
    , summary : Summary
    , trend : List ( Int, Int )
    , topPaths : List TopPath
    , countries : List Count
    , referrers : List Count
    , kudosTotal : Int
    , kudos : List Count
    , import_ : Import
    }


type alias Model =
    { filters : Filters
    , report : Maybe Report
    , error : Maybe String
    , referrerVersion : Int
    }


type Msg
    = Loaded (Result Api.Error Report)
    | SetRange String
    | TypeReferrer String
    | ReferrerSettled Int
    | SetFilter String String
    | ClearFilter String
    | Reset


ranges : List ( String, String )
ranges =
    [ ( "24h", "Last 24 hours" ), ( "7d", "Last 7 days" ), ( "30d", "Last 30 days" ), ( "90d", "Last 90 days" ), ( "all", "All time" ) ]


directReferrer : String
directReferrer =
    "direct"


listLimit : Int
listLimit =
    50



-- QUERY STRING


parseQuery : String -> Filters
parseQuery search =
    let
        pairs =
            search
                |> String.dropLeft
                    (if String.startsWith "?" search then
                        1

                     else
                        0
                    )
                |> String.split "&"
                |> List.filterMap
                    (\kv ->
                        case String.split "=" kv of
                            [ k, v ] ->
                                Just ( k, String.replace "+" " " v |> Url.percentDecode |> Maybe.withDefault v )

                            _ ->
                                Nothing
                    )
                |> Dict.fromList

        get k =
            Dict.get k pairs |> Maybe.withDefault ""

        range =
            if List.any (\( k, _ ) -> k == get "range") ranges then
                get "range"

            else
                "7d"
    in
    { range = range, referrer = get "referrer", path = get "path", country = get "country" }


toQuery : Filters -> String
toQuery f =
    [ ( "range", f.range ), ( "referrer", f.referrer ), ( "path", f.path ), ( "country", f.country ) ]
        |> List.filter (\( k, v ) -> v /= "" && not (k == "range" && v == "7d"))
        |> List.map (\( k, v ) -> k ++ "=" ++ Url.percentEncode v)
        |> String.join "&"
        |> (\q ->
                if q == "" then
                    ""

                else
                    "?" ++ q
           )



-- LOADING


reportDecoder : D.Decoder Report
reportDecoder =
    let
        maybeFloat =
            D.nullable D.float

        summary =
            D.map3 Summary (D.field "views" D.int) (D.field "sessions" D.int) (D.field "avg_duration_seconds" maybeFloat)

        topPath =
            D.map4 TopPath
                (D.field "path" (D.nullable D.string) |> D.map (Maybe.withDefault ""))
                (D.field "views" D.int)
                (D.field "sessions" D.int)
                (D.field "avg_duration_seconds" maybeFloat)

        count k n =
            D.map2 Count (D.field k (D.nullable D.string) |> D.map (Maybe.withDefault "")) (D.field n D.int)

        import_ =
            D.map4 Import
                (D.field "done" D.bool)
                (D.field "imported_at" (D.nullable D.string))
                (D.field "rows" (D.nullable D.int))
                (D.field "error" (D.nullable D.string))

        report =
            D.field "report"
                (D.map5 (\s t p c r -> { summary = s, trend = t, topPaths = p, countries = c, referrers = r })
                    (D.field "summary" summary)
                    (D.field "trend" (D.list (D.map2 Tuple.pair (D.field "at" D.int) (D.field "views" D.int))))
                    (D.field "top_paths" (D.list topPath))
                    (D.field "top_countries" (D.list (count "country" "sessions")))
                    (D.field "top_referrers" (D.list (count "source" "sessions")))
                )
    in
    D.map5
        (\range r kTotal k imp ->
            { range = range
            , summary = r.summary
            , trend = r.trend
            , topPaths = r.topPaths
            , countries = r.countries
            , referrers = r.referrers
            , kudosTotal = kTotal
            , kudos = k
            , import_ = imp
            }
        )
        (D.field "range" D.string)
        report
        (D.at [ "kudos", "total" ] D.int)
        (D.at [ "kudos", "by_path" ] (D.list (count "path" "count")))
        (D.field "import" import_)


load : Filters -> Cmd Msg
load f =
    Api.call "analytics"
        (E.object [ ( "range", E.string f.range ), ( "referrer", E.string f.referrer ), ( "path", E.string f.path ), ( "country", E.string f.country ) ])
        reportDecoder
        Loaded


init : String -> ( Model, Cmd Msg )
init search =
    let
        filters =
            parseQuery search
    in
    ( { filters = filters, report = Nothing, error = Nothing, referrerVersion = 0 }, load filters )


apply : Filters -> Model -> ( Model, Cmd Msg )
apply filters model =
    ( { model | filters = filters }
    , Cmd.batch [ load filters, Ports.navigate { url = "/admin/analytics" ++ toQuery filters, replace = True } ]
    )


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    let
        f =
            model.filters
    in
    case msg of
        Loaded (Ok r) ->
            ( { model | report = Just r, error = Nothing }, Cmd.none )

        Loaded (Err e) ->
            ( { model | error = Just (Api.errorText e) }, Cmd.none )

        SetRange r ->
            apply { f | range = r } model

        TypeReferrer r ->
            let
                v =
                    model.referrerVersion + 1
            in
            ( { model | filters = { f | referrer = r }, referrerVersion = v }
            , Process.sleep 400 |> Task.perform (\_ -> ReferrerSettled v)
            )

        ReferrerSettled v ->
            if v == model.referrerVersion then
                apply f model

            else
                ( model, Cmd.none )

        SetFilter field v ->
            apply (setField field v f) model

        ClearFilter field ->
            apply (setField field "" f) model

        Reset ->
            apply { f | path = "", country = "", referrer = "" } model


setField : String -> String -> Filters -> Filters
setField field v f =
    case field of
        "path" ->
            { f | path = v }

        "country" ->
            { f | country = v }

        "referrer" ->
            { f | referrer = v }

        _ ->
            f



-- FORMATTING


formatDuration : Maybe Float -> String
formatDuration secs =
    case secs of
        Nothing ->
            "--"

        Just s ->
            let
                total =
                    round s
            in
            String.fromInt (total // 60) ++ "m " ++ String.fromInt (modBy 60 total) ++ "s"


maxOf : (a -> Int) -> List a -> Int
maxOf get list =
    List.map get list |> List.maximum |> Maybe.withDefault 0


barPct : Int -> Int -> Float
barPct v m =
    if m <= 0 then
        0

    else
        toFloat v / toFloat m * 100


{-| A bucket with any views always shows a sliver next to a tall spike. -}
trendBarPct : Int -> Int -> Float
trendBarPct v m =
    if v == 0 || m <= 0 then
        0

    else
        max (toFloat v / toFloat m * 100) 6


monthAbbr : Time.Month -> String
monthAbbr m =
    case m of
        Time.Jan ->
            "Jan"

        Time.Feb ->
            "Feb"

        Time.Mar ->
            "Mar"

        Time.Apr ->
            "Apr"

        Time.May ->
            "May"

        Time.Jun ->
            "Jun"

        Time.Jul ->
            "Jul"

        Time.Aug ->
            "Aug"

        Time.Sep ->
            "Sep"

        Time.Oct ->
            "Oct"

        Time.Nov ->
            "Nov"

        Time.Dec ->
            "Dec"


{-| Bucket start (unix seconds, UTC) as "3pm", "Jan 5" or "Jan 2026". -}
trendLabel : String -> Int -> String
trendLabel range at =
    let
        t =
            Time.millisToPosix (at * 1000)

        hour =
            Time.toHour Time.utc t
    in
    case range of
        "24h" ->
            String.fromInt
                (if modBy 12 hour == 0 then
                    12

                 else
                    modBy 12 hour
                )
                ++ (if hour < 12 then
                        "am"

                    else
                        "pm"
                   )

        "all" ->
            monthAbbr (Time.toMonth Time.utc t) ++ " " ++ String.fromInt (Time.toYear Time.utc t)

        _ ->
            monthAbbr (Time.toMonth Time.utc t) ++ " " ++ String.fromInt (Time.toDay Time.utc t)



-- MAP


mapW : Float
mapW =
    720


mapH : Float
mapH =
    360


latMax : Float
latMax =
    83


latMin : Float
latMin =
    -58


{-| Equirectangular, clipped to 58°S..83°N. -}
project : Float -> Float -> ( Float, Float )
project lat lon =
    ( (lon + 180) / 360 * mapW, (latMax - lat) / (latMax - latMin) * mapH )


{-| Area-proportional, so 4x the sessions reads as 4x, not 16x. -}
bubbleRadius : Int -> Int -> Float
bubbleRadius n m =
    if m <= 0 then
        3

    else
        3 + 17 * sqrt (toFloat n / toFloat m)


bubbleOpacity : Int -> Int -> Float
bubbleOpacity n m =
    if m <= 0 then
        0.4

    else
        0.35 + 0.55 * (toFloat n / toFloat m)



-- VIEW


view : Model -> Html Msg
view model =
    div [ class "mx-auto max-w-3xl" ]
        [ Ui.adminHeader "Analytics" [ ( "/admin", "Posts" ), ( "/admin/viewers", "Viewers" ) ] Nothing
        , filterForm model.filters
        , activeFilters model.filters
        , case model.error of
            Just e ->
                div [ class "mb-6 border border-signal p-3 text-[13px] text-signal" ] [ text e ]

            Nothing ->
                text ""
        , case model.report of
            Nothing ->
                div [ class "text-[13px] text-ink-3" ] [ text "Loading…" ]

            Just r ->
                reportView model.filters r
        ]


filterForm : Filters -> Html Msg
filterForm f =
    div [ class "mb-4 flex flex-wrap items-end gap-4" ]
        [ div []
            [ label [ class "label" ] [ text "Time range" ]
            , select [ class "mt-1 block border border-ink bg-paper px-3 py-2 text-[14px]", onInput SetRange ]
                (List.map (\( k, l ) -> option [ value k, A.selected (k == f.range) ] [ text l ]) ranges)
            ]
        , div []
            [ label [ class "label" ] [ text "Referrer contains" ]
            , input [ type_ "text", class "mt-1 block border border-ink bg-paper px-3 py-2 text-[14px]", value f.referrer, A.placeholder "e.g. google", onInput TypeReferrer ] []
            ]
        ]


activeFilters : Filters -> Html Msg
activeFilters f =
    let
        chip field labelText v =
            if v == "" then
                []

            else
                [ button [ type_ "button", onClick (ClearFilter field), class "mark text-[12px]" ] [ text (labelText ++ ": " ++ v ++ " ×") ] ]
    in
    if f.path == "" && f.country == "" && f.referrer == "" then
        text ""

    else
        div [ class "mb-8 flex flex-wrap items-center gap-2" ]
            ([ span [ class "label" ] [ text "Filtered by" ] ]
                ++ chip "path" "Path" f.path
                ++ chip "country" "Country" f.country
                ++ chip "referrer"
                    "Referrer"
                    (if f.referrer == directReferrer then
                        "Direct"

                     else
                        f.referrer
                    )
                ++ [ button [ type_ "button", onClick Reset, class "text-[13px] text-ink-2 !shadow-[inset_0_-1px_0_var(--color-rule)] hover:!text-ink" ] [ text "Reset" ] ]
            )


stat : String -> String -> Html msg
stat value_ labelText =
    div []
        [ div [ class "mark font-display text-[28px] font-bold text-ink" ] [ text value_ ]
        , div [ class "label mt-1" ] [ text labelText ]
        ]


empty : String -> Html msg
empty msg =
    div [ class "text-[13px] text-ink-3" ] [ text msg ]


reportView : Filters -> Report -> Html Msg
reportView f r =
    div []
        [ importNote r.import_
        , div [ class "mb-10 grid grid-cols-2 gap-4 border-y border-ink py-6 text-center sm:grid-cols-4" ]
            [ stat (String.fromInt r.summary.views) "Page views"
            , stat (String.fromInt r.summary.sessions) "Sessions"
            , stat (formatDuration r.summary.avgDuration) "Avg time on page"
            , stat (String.fromInt r.kudosTotal) "Kudos"
            ]
        , section [ class "mb-10" ]
            [ h2 [ class "label mb-3" ] [ text "Views over time" ]
            , trendView r
            ]
        , section [ class "mb-10" ]
            [ h2 [ class "label mb-3" ] [ text "Where in the world" ]
            , mapView f r.countries
            ]
        , div [ class "grid gap-10 sm:grid-cols-2" ]
            [ section []
                [ h2 [ class "label mb-3" ] [ text "Top pages" ]
                , rows
                    (List.map
                        (\p ->
                            { field = "path"
                            , value = p.path
                            , active = f.path == p.path
                            , pct = barPct p.views (maxOf .views r.topPaths)
                            , left = text p.path
                            , right = String.fromInt p.views ++ " views · " ++ String.fromInt p.sessions ++ " sessions · " ++ formatDuration p.avgDuration
                            }
                        )
                        r.topPaths
                    )
                    "No page views yet."
                , truncated r.topPaths
                ]
            , section []
                [ h2 [ class "label mb-3" ] [ text "Top countries" ]
                , rows
                    (List.map
                        (\c ->
                            { field = "country"
                            , value = c.key
                            , active = f.country == c.key
                            , pct = barPct c.n (maxOf .n r.countries)
                            , left = text (Ui.flag c.key ++ " " ++ c.key)
                            , right = String.fromInt c.n ++ " sessions"
                            }
                        )
                        r.countries
                    )
                    "No page views yet."
                , truncated r.countries
                ]
            , section [ class "sm:col-span-2" ]
                [ h2 [ class "label mb-3" ] [ text "Kudos by page" ]
                , rows
                    (List.map
                        (\k ->
                            { field = "path", value = k.key, active = f.path == k.key, pct = barPct k.n (maxOf .n r.kudos), left = text k.key, right = String.fromInt k.n ++ " kudos" }
                        )
                        r.kudos
                    )
                    "No kudos yet."
                ]
            , section [ class "sm:col-span-2" ]
                [ h2 [ class "label mb-3" ] [ text "Top referrers" ]
                , rows
                    (List.map
                        (\ref ->
                            let
                                v =
                                    if ref.key == "Direct" then
                                        directReferrer

                                    else
                                        ref.key
                            in
                            { field = "referrer", value = v, active = f.referrer == v, pct = barPct ref.n (maxOf .n r.referrers), left = text ref.key, right = String.fromInt ref.n ++ " sessions" }
                        )
                        r.referrers
                    )
                    "No page views yet."
                , truncated r.referrers
                ]
            ]
        ]


importNote : Import -> Html msg
importNote imp =
    case imp.error of
        Just e ->
            div [ class "mb-6 border border-signal p-3 text-[13px] text-signal" ]
                [ text ("The one-time import of the old analytics failed and will retry on the next restart. Nothing was changed. " ++ e) ]

        Nothing ->
            text ""


truncated : List a -> Html msg
truncated list =
    if List.length list == listLimit then
        div [ class "mt-2 text-[11.5px] text-ink-3" ] [ text ("Showing the top " ++ String.fromInt listLimit ++ ". Narrow the filters above to see more.") ]

    else
        text ""


type alias Row =
    { field : String, value : String, active : Bool, pct : Float, left : Html Msg, right : String }


rows : List Row -> String -> Html Msg
rows list emptyMsg =
    if List.isEmpty list then
        empty emptyMsg

    else
        div [ class "max-h-[380px] divide-y divide-rule overflow-y-auto border-t border-ink" ]
            (List.map
                (\row ->
                    button
                        [ type_ "button"
                        , onClick (SetFilter row.field row.value)
                        , class "relative flex w-full items-center justify-between gap-4 py-2.5 text-left hover:bg-paper-2"
                        , A.classList [ ( "bg-paper-2", row.active ) ]
                        ]
                        [ span [ class "absolute inset-y-0 left-0 z-0 bar-fill", style "width" (String.fromFloat row.pct ++ "%") ] []
                        , span [ class "relative z-10 truncate text-[13px] text-ink" ] [ row.left ]
                        , span [ class "relative z-10 shrink-0 text-[13px] text-ink-2" ] [ text row.right ]
                        ]
                )
                list
            )


trendView : Report -> Html Msg
trendView r =
    let
        m =
            maxOf Tuple.second r.trend
    in
    case ( List.head r.trend, List.head (List.reverse r.trend) ) of
        ( Just ( first, _ ), Just ( last, _ ) ) ->
            div []
                [ div [ class "flex h-20 items-end gap-px border-b border-ink" ]
                    (List.map
                        (\( at, v ) ->
                            div
                                [ class "min-w-px flex-1 bg-lime transition-colors hover:bg-ink"
                                , style "height" (String.fromFloat (trendBarPct v m) ++ "%")
                                , A.title (trendLabel r.range at ++ " — " ++ String.fromInt v ++ " " ++ Ui.plural v "view")
                                ]
                                []
                        )
                        r.trend
                    )
                , div [ class "mt-1.5 flex justify-between text-[11px] text-ink-3" ]
                    [ span [] [ text (trendLabel r.range first) ], span [] [ text (trendLabel r.range last) ] ]
                ]

        _ ->
            empty "No page views yet."


mapView : Filters -> List Count -> Html Msg
mapView f countries =
    let
        m =
            maxOf .n countries

        mapped =
            List.filterMap (\c -> Dict.get c.key centroids |> Maybe.map (\( lat, lon ) -> ( c, project lat lon ))) countries

        line x1 y1 x2 y2 =
            Svg.line [ SA.x1 (String.fromFloat x1), SA.y1 (String.fromFloat y1), SA.x2 (String.fromFloat x2), SA.y2 (String.fromFloat y2), SA.stroke "var(--color-rule)" ] []
    in
    if List.isEmpty mapped then
        empty "No page views yet."

    else
        Svg.svg [ SA.viewBox ("0 0 " ++ String.fromFloat mapW ++ " " ++ String.fromFloat mapH), SA.class "w-full border border-ink" ]
            (List.map (\lon -> line (Tuple.first (project 0 (toFloat lon))) 0 (Tuple.first (project 0 (toFloat lon))) mapH) (List.range -6 6 |> List.map ((*) 30))
                ++ List.map (\lat -> line 0 (Tuple.second (project (toFloat lat) 0)) mapW (Tuple.second (project (toFloat lat) 0))) (List.range -2 4 |> List.map ((*) 20))
                ++ List.map
                    (\( c, ( x, y ) ) ->
                        Svg.circle
                            [ SA.cx (String.fromFloat x)
                            , SA.cy (String.fromFloat y)
                            , SA.r (String.fromFloat (bubbleRadius c.n m))
                            , SA.class
                                ("cursor-pointer fill-lime transition-opacity hover:opacity-100"
                                    ++ (if f.country == c.key then
                                            " stroke-ink"

                                        else
                                            ""
                                       )
                                )
                            , SA.strokeWidth "1.5"
                            , SA.style ("opacity: " ++ String.fromFloat (bubbleOpacity c.n m))
                            , Svg.Events.onClick (SetFilter "country" c.key)
                            ]
                            [ Svg.title [] [ Svg.text (c.key ++ " — " ++ String.fromInt c.n ++ " " ++ Ui.plural c.n "session") ] ]
                    )
                    mapped
            )
