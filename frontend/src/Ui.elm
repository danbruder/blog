module Ui exposing (adminHeader, flag, link, plural, primaryButton)

import Html exposing (Html, a, button, div, h1, text)
import Html.Attributes exposing (class, href)
import Html.Events exposing (onClick)


link : String -> String -> Html msg
link url label =
    a [ href url, class "text-[13px] text-ink-2 !shadow-[inset_0_-1px_0_var(--color-rule)] hover:!text-ink" ] [ text label ]


primaryButton : List (Html.Attribute msg) -> String -> Html msg
primaryButton attrs label =
    button
        (class "border border-ink bg-ink px-4 py-2 text-[13px] font-semibold text-paper transition-colors hover:bg-lime hover:text-on-lime disabled:opacity-50" :: attrs)
        [ text label ]


{-| The page title and the links to the other admin pages. -}
adminHeader : String -> List ( String, String ) -> Maybe ( String, msg ) -> Html msg
adminHeader title links action =
    div [ class "mb-8 flex items-center justify-between gap-4" ]
        [ h1 [ class "font-display text-[28px] font-bold tracking-[-0.03em] text-ink" ] [ text title ]
        , div [ class "flex items-center gap-4" ]
            (List.map (\( url, label ) -> link url label) links
                ++ (case action of
                        Just ( label, msg ) ->
                            [ primaryButton [ onClick msg ] label ]

                        Nothing ->
                            []
                   )
                ++ [ a [ href "/admin/logout", class "text-[13px] text-ink-2 !shadow-[inset_0_-1px_0_var(--color-rule)] hover:!text-ink" ] [ text "Log out" ] ]
            )
        ]


plural : Int -> String -> String
plural n word =
    if n == 1 then
        word

    else
        word ++ "s"


{-| ISO 3166 alpha-2 to a flag emoji. -}
flag : String -> String
flag code =
    let
        chars =
            String.toList code
    in
    if List.length chars == 2 && List.all Char.isUpper chars then
        chars |> List.map (\c -> Char.fromCode (Char.toCode c + 0x0001F1A5)) |> String.fromList

    else
        "🏳️"
