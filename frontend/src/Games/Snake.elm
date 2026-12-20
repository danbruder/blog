module Games.Snake exposing (Model, Msg, dirForKey, fruit, init, subscriptions, update, view)

{-| A view onto the one shared snake board (src/games/snake.rs). -}

import Browser.Dom
import Browser.Events
import Html exposing (Html, button, div, h4, input, li, p, span, text, ul)
import Html.Attributes as A exposing (class, style)
import Html.Events exposing (onBlur, onClick, onDoubleClick, onInput, onSubmit)
import Json.Decode as D
import Json.Encode as E
import Ports
import Svg
import Svg.Attributes as SA
import Task


type alias Player =
    { id : String, name : String, color : String, score : Int, body : List ( Int, Int ) }


type alias Board =
    { cols : Int, rows : Int, players : List Player, foods : List ( Int, Int ) }


type alias Model =
    { you : Maybe String
    , board : Board
    , connected : Bool
    , full : Bool
    , editing : Maybe String
    }


type Msg
    = In D.Value
    | Status Bool
    | Steer String
    | EditName
    | TypeName String
    | SubmitName
    | CancelEdit
    | Focused


cell : Int
cell =
    18


init : ( Model, Cmd Msg )
init =
    ( { you = Nothing, board = { cols = 40, rows = 28, players = [], foods = [] }, connected = False, full = False, editing = Nothing }, Cmd.none )


point : D.Decoder ( Int, Int )
point =
    D.map2 Tuple.pair (D.index 0 D.int) (D.index 1 D.int)


type Incoming
    = Hello String
    | State Board
    | Full


incoming : D.Decoder Incoming
incoming =
    D.field "t" D.string
        |> D.andThen
            (\t ->
                case t of
                    "hello" ->
                        D.map Hello (D.field "you" D.string)

                    "state" ->
                        D.map State
                            (D.map4 Board
                                (D.field "cols" D.int)
                                (D.field "rows" D.int)
                                (D.field "players"
                                    (D.list
                                        (D.map5 Player
                                            (D.field "id" D.string)
                                            (D.field "name" D.string)
                                            (D.field "color" D.string)
                                            (D.field "score" D.int)
                                            (D.field "body" (D.list point))
                                        )
                                    )
                                )
                                (D.field "foods" (D.list point))
                            )

                    "full" ->
                        D.succeed Full

                    _ ->
                        D.fail t
            )


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    case msg of
        In value ->
            case D.decodeValue incoming value of
                Ok (Hello id) ->
                    ( { model | you = Just id, full = False }, Cmd.none )

                Ok (State board) ->
                    ( { model | board = board }, Cmd.none )

                Ok Full ->
                    ( { model | full = True }, Cmd.none )

                Err _ ->
                    ( model, Cmd.none )

        Status up ->
            ( { model | connected = up }, Cmd.none )

        Steer dir ->
            ( model, Ports.gameOut (E.object [ ( "t", E.string "dir" ), ( "dir", E.string dir ) ]) )

        EditName ->
            let
                current =
                    model.board.players |> List.filter (\pl -> Just pl.id == model.you) |> List.head |> Maybe.map .name |> Maybe.withDefault ""
            in
            ( { model | editing = Just current }, Browser.Dom.focus "snake-name" |> Task.attempt (\_ -> Focused) )

        TypeName n ->
            ( { model | editing = Just n }, Cmd.none )

        SubmitName ->
            ( { model | editing = Nothing }
            , case model.editing of
                Just n ->
                    Ports.gameOut (E.object [ ( "t", E.string "rename" ), ( "name", E.string n ) ])

                Nothing ->
                    Cmd.none
            )

        CancelEdit ->
            ( { model | editing = Nothing }, Cmd.none )

        Focused ->
            ( model, Cmd.none )


dirForKey : String -> Maybe String
dirForKey key =
    if List.member key [ "ArrowUp", "w", "W" ] then
        Just "up"

    else if List.member key [ "ArrowDown", "s", "S" ] then
        Just "down"

    else if List.member key [ "ArrowLeft", "a", "A" ] then
        Just "left"

    else if List.member key [ "ArrowRight", "d", "D" ] then
        Just "right"

    else
        Nothing


subscriptions : Model -> Sub Msg
subscriptions model =
    Sub.batch
        [ Ports.gameIn In
        , Ports.gameStatus Status
        , if model.editing == Nothing then
            -- Don't steer while typing a new name.
            Browser.Events.onKeyDown
                (D.field "key" D.string
                    |> D.andThen
                        (\k ->
                            case dirForKey k of
                                Just d ->
                                    D.succeed (Steer d)

                                Nothing ->
                                    D.fail k
                        )
                )

          else
            Sub.none
        ]


fruits : List String
fruits =
    [ "🍎", "🍊", "🍋", "🍇", "🍓", "🍉", "🍒", "🍑", "🍍", "🥝", "🍌", "🫐" ]


{-| Fixed per cell, so a pellet keeps its fruit while it sits there. -}
fruit : ( Int, Int ) -> String
fruit ( x, y ) =
    fruits |> List.drop (modBy (List.length fruits) (x * 31 + y * 7)) |> List.head |> Maybe.withDefault "🍎"


view : Model -> Html Msg
view model =
    let
        b =
            model.board

        n =
            String.fromInt
    in
    div [ class "h-full flex flex-col p-4" ]
        [ div [ class "flex-1 min-h-0 flex flex-col md:flex-row gap-4" ]
            [ div [ class "flex flex-col min-w-0 min-h-0 flex-1" ]
                [ div [ class "flex-1 min-h-0 flex items-center justify-center" ]
                    [ Svg.svg
                        [ SA.viewBox ("0 0 " ++ n (b.cols * cell) ++ " " ++ n (b.rows * cell))
                        , SA.class "snake bg-zinc-800 max-w-full max-h-full h-auto w-auto"
                        , SA.preserveAspectRatio "xMidYMid meet"
                        ]
                        (List.map
                            (\( x, y ) ->
                                Svg.text_
                                    [ SA.x (String.fromFloat (toFloat (x * cell) + toFloat cell / 2))
                                    , SA.y (String.fromFloat (toFloat (y * cell) + toFloat cell / 2))
                                    , SA.fontSize (n cell)
                                    , SA.textAnchor "middle"
                                    , SA.dominantBaseline "central"
                                    ]
                                    [ Svg.text (fruit ( x, y )) ]
                            )
                            b.foods
                            ++ List.concatMap (snakeView model.you) b.players
                        )
                    ]
                , p [ class "label mt-3 text-center normal-case tracking-normal" ] [ text "Arrow keys or WASD to steer · crash and you respawn" ]
                , div [ class "flex justify-center items-center gap-3 mt-4 md:hidden" ]
                    (List.map (\( d, l ) -> button [ onClick (Steer d), class "border border-ink px-3 py-2" ] [ text l ]) [ ( "left", "←" ), ( "up", "↑" ), ( "down", "↓" ), ( "right", "→" ) ])
                ]
            , div [ class "w-full md:w-56 shrink-0 md:max-h-full md:overflow-y-auto" ]
                [ h4 [ class "text-lg text-gray-400 mb-3" ] [ text ("Players (" ++ n (List.length b.players) ++ ")") ]
                , ul [ class "space-y-2" ]
                    (List.map (playerRow model) b.players
                        ++ (if List.isEmpty b.players then
                                [ li [ class "text-gray-500 px-3" ]
                                    [ text
                                        (if model.full then
                                            "The board is full. Try again in a bit."

                                         else if model.connected then
                                            "Waiting for players…"

                                         else
                                            "Connecting…"
                                        )
                                    ]
                                ]

                            else
                                []
                           )
                    )
                ]
            ]
        ]


snakeView : Maybe String -> Player -> List (Svg.Svg msg)
snakeView you player =
    let
        mine =
            you == Just player.id
    in
    List.indexedMap
        (\idx ( x, y ) ->
            Svg.rect
                [ SA.x (String.fromInt (x * cell + 1))
                , SA.y (String.fromInt (y * cell + 1))
                , SA.width (String.fromInt (cell - 2))
                , SA.height (String.fromInt (cell - 2))
                , SA.rx "3"
                , SA.fill player.color
                , SA.fillOpacity
                    (if idx == 0 then
                        "1"

                     else
                        "0.75"
                    )
                , SA.stroke
                    (if mine then
                        "#fafafa"

                     else
                        "none"
                    )
                , SA.strokeWidth
                    (if mine && idx == 0 then
                        "2"

                     else
                        "0"
                    )
                ]
                []
        )
        player.body


playerRow : Model -> Player -> Html Msg
playerRow model player =
    let
        mine =
            model.you == Just player.id
    in
    li
        [ class "flex items-center justify-between px-3 py-2 rounded-lg"
        , class
            (if mine then
                "bg-zinc-700"

             else
                "bg-zinc-800"
            )
        ]
        [ span [ class "flex items-center space-x-2 min-w-0" ]
            [ span [ class "w-3 h-3 rounded-full shrink-0", style "background" player.color ] []
            , case ( mine, model.editing ) of
                ( True, Just name ) ->
                    Html.form [ onSubmit SubmitName, class "min-w-0" ]
                        [ input
                            [ A.id "snake-name"
                            , A.type_ "text"
                            , A.value name
                            , A.maxlength 20
                            , onInput TypeName
                            , onBlur CancelEdit
                            , class "bg-zinc-900 text-zinc-100 rounded px-2 py-0.5 text-sm w-32"
                            ]
                            []
                        ]

                ( True, Nothing ) ->
                    span [ onDoubleClick EditName, A.title "Double-click to rename", class "truncate text-zinc-200 cursor-pointer border-b border-dashed border-zinc-600" ]
                        [ text player.name, span [ class "text-gray-500" ] [ text " (you)" ] ]

                _ ->
                    span [ class "truncate text-zinc-200" ] [ text player.name ]
            ]
        , span [ class "text-zinc-400 font-fancy" ] [ text (String.fromInt player.score) ]
        ]
