module Games.Sand exposing (Model, Msg, init, subscriptions, update, view)

{-| The palette and buttons for the shared sand box. The grid itself is
drawn by assets/js/app.js onto `#sand-canvas` (9,600 cells every 66 ms is
a canvas job); this says what to paint with.
-}

import Html exposing (Html, button, canvas, div, text)
import Html.Attributes as A exposing (class, style)
import Html.Events exposing (onClick)
import Ports


type alias Model =
    { selected : Int, connected : Bool }


type Msg
    = Select Int
    | Clear
    | Status Bool


elements : List ( String, Int )
elements =
    [ ( "Sand", 1 ), ( "Water", 2 ), ( "Stone", 3 ), ( "Wood", 4 ), ( "Fire", 5 ), ( "Erase", 0 ) ]


init : ( Model, Cmd Msg )
init =
    ( { selected = 1, connected = False }, Ports.sandSelect 1 )


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    case msg of
        Select code ->
            ( { model | selected = code }, Ports.sandSelect code )

        Clear ->
            ( model, Ports.sandClear () )

        Status up ->
            ( { model | connected = up }, Cmd.none )


subscriptions : Model -> Sub Msg
subscriptions _ =
    Ports.gameStatus Status


view : Model -> Html Msg
view model =
    div [ class "h-full flex flex-col p-4 gap-3" ]
        [ div [ class "shrink-0 flex flex-wrap items-center gap-2" ]
            (List.map
                (\( label, code ) ->
                    button
                        [ A.type_ "button"
                        , onClick (Select code)
                        , class "!rounded-lg !border px-3 py-1.5 text-sm !shadow-none"
                        , class
                            (if model.selected == code then
                                "!border-sky-300 text-sky-200 bg-zinc-700"

                             else
                                "!border-zinc-600 text-zinc-300 bg-zinc-800"
                            )
                        ]
                        [ text label ]
                )
                elements
                ++ [ button [ A.type_ "button", onClick Clear, class "!rounded-lg !border !border-zinc-600 !shadow-none px-3 py-1.5 text-sm text-zinc-300 bg-zinc-800 ml-auto" ] [ text "Clear" ] ]
            )
        , div [ class "flex-1 min-h-0 flex items-center justify-center" ]
            [ canvas
                [ A.id "sand-canvas"
                , A.attribute "data-w" "120"
                , A.attribute "data-h" "80"
                , class "border border-zinc-700 rounded max-h-full max-w-full"
                , style "image-rendering" "pixelated"
                , style "aspect-ratio" "120 / 80"
                , style "width" "auto"
                , style "height" "100%"
                ]
                []
            ]
        ]
