module Admin.Editor exposing (Model, Msg, init, subscriptions, update, view)

{-| New/edit post: the same fields as the old LiveView form, a live
preview rendered by the server (same markdown as the site), autosave
every 30 seconds while there are unsaved changes, and a full-screen
writing mode (Esc leaves it).
-}

import Admin.Post as Post exposing (Post)
import Api
import Browser.Events
import Dict exposing (Dict)
import Html exposing (Html, button, div, input, label, option, select, span, text, textarea)
import Html.Attributes as A exposing (class, type_, value)
import Html.Events exposing (onCheck, onClick, onInput, onSubmit)
import Json.Decode as D
import Json.Encode as E
import Ports
import Process
import Task
import Time
import Ui


type alias Fields =
    { title : String
    , slug : String
    , body : String
    , kind : String
    , published : Bool
    , category : String
    , tags : String
    , publishedAt : String
    }


type alias Model =
    { id : Maybe Int
    , fields : Fields
    , loaded : Bool
    , errors : Dict String String
    , error : Maybe String
    , previewHtml : String
    , previewVersion : Int
    , dirty : Bool
    , saving : Bool
    , lastSaved : Maybe Time.Posix
    , zone : Time.Zone
    , fullscreen : Bool
    }


type Field
    = Title
    | Slug
    | Body
    | Kind
    | Category
    | Tags
    | PublishedAt


type Msg
    = Loaded (Result Api.Error Post)
    | Set Field String
    | SetPublished Bool
    | Slugify
    | Slugified (Result Api.Error String)
    | RenderPreview Int
    | Previewed Int (Result Api.Error String)
    | Save
    | Saved (Result Api.Error Post)
    | AutosaveTick Time.Posix
    | Autosaved Fields Time.Posix (Result Api.Error Post)
    | GotZone Time.Zone
    | ToggleFullscreen
    | ExitFullscreen


{-| `today` is "YYYY-MM-DD", the default date for a new post. -}
init : Int -> String -> ( Model, Cmd Msg )
init id today =
    let
        blank =
            { title = "", slug = "", body = "", kind = "post", published = True, category = "", tags = "", publishedAt = today }

        model =
            { id = Nothing
            , fields = blank
            , loaded = id == 0
            , errors = Dict.empty
            , error = Nothing
            , previewHtml = ""
            , previewVersion = 0
            , dirty = False
            , saving = False
            , lastSaved = Nothing
            , zone = Time.utc
            , fullscreen = False
            }

        zone =
            Task.perform GotZone Time.here
    in
    if id == 0 then
        ( model, zone )

    else
        ( { model | id = Just id }
        , Cmd.batch [ zone, Api.call "getPost" (E.object [ ( "id", E.int id ) ]) Post.decoder Loaded ]
        )


fromPost : Post -> Fields
fromPost p =
    { title = p.title, slug = p.slug, body = p.body, kind = p.kind, published = p.published, category = p.category, tags = p.tags, publishedAt = p.publishedAt }


encode : Maybe Int -> Fields -> E.Value
encode id f =
    E.object
        ([ ( "title", E.string f.title )
         , ( "slug", E.string f.slug )
         , ( "body", E.string f.body )
         , ( "kind", E.string f.kind )
         , ( "published", E.bool f.published )
         , ( "category", E.string f.category )
         , ( "tags", E.string f.tags )
         , ( "published_at", E.string f.publishedAt )
         ]
            ++ (case id of
                    Just i ->
                        [ ( "id", E.int i ) ]

                    Nothing ->
                        []
               )
        )


save : (Result Api.Error Post -> Msg) -> Model -> Cmd Msg
save toMsg model =
    Api.call "savePost" (encode model.id model.fields) Post.decoder toMsg


schedulePreview : Model -> ( Model, Cmd Msg )
schedulePreview model =
    let
        v =
            model.previewVersion + 1
    in
    ( { model | previewVersion = v }, Process.sleep 250 |> Task.perform (\_ -> RenderPreview v) )


update : Msg -> Model -> ( Model, Cmd Msg )
update msg model =
    let
        fields =
            model.fields
    in
    case msg of
        Loaded (Ok post) ->
            schedulePreview { model | fields = fromPost post, loaded = True }

        Loaded (Err e) ->
            ( { model | error = Just (Api.errorText e) }, Cmd.none )

        Set field v ->
            let
                next =
                    case field of
                        Title ->
                            { fields | title = v }

                        Slug ->
                            { fields | slug = v }

                        Body ->
                            { fields | body = v }

                        Kind ->
                            { fields | kind = v }

                        Category ->
                            { fields | category = v }

                        Tags ->
                            { fields | tags = v }

                        PublishedAt ->
                            { fields | publishedAt = v }

                changed =
                    { model | fields = next, dirty = True }
            in
            if field == Body then
                schedulePreview changed

            else
                ( changed, Cmd.none )

        SetPublished v ->
            ( { model | fields = { fields | published = v }, dirty = True }, Cmd.none )

        Slugify ->
            ( model, Api.call "slugify" (E.object [ ( "title", E.string fields.title ) ]) (D.field "slug" D.string) Slugified )

        Slugified (Ok slug) ->
            ( { model | fields = { fields | slug = slug }, dirty = True }, Cmd.none )

        Slugified (Err _) ->
            ( model, Cmd.none )

        RenderPreview v ->
            if v == model.previewVersion then
                ( model, Api.call "preview" (E.object [ ( "body", E.string fields.body ) ]) (D.field "html" D.string) (Previewed v) )

            else
                ( model, Cmd.none )

        Previewed v (Ok html) ->
            if v == model.previewVersion then
                ( { model | previewHtml = html }, Cmd.none )

            else
                ( model, Cmd.none )

        Previewed _ (Err _) ->
            ( model, Cmd.none )

        Save ->
            ( { model | saving = True }, save Saved model )

        Saved (Ok _) ->
            ( { model | dirty = False }, Ports.navigate { url = "/admin", replace = False } )

        Saved (Err (Api.Invalid errs)) ->
            ( { model | saving = False, errors = errs, error = Nothing }, Cmd.none )

        Saved (Err e) ->
            ( { model | saving = False, error = Just (Api.errorText e) }, Cmd.none )

        AutosaveTick now ->
            if model.dirty && model.loaded && not model.saving && valid fields then
                ( { model | saving = True }, save (Autosaved fields now) model )

            else
                ( model, Cmd.none )

        Autosaved snapshot now (Ok post) ->
            ( { model
                | saving = False
                , id = Just post.id
                , dirty = model.fields /= snapshot
                , lastSaved = Just now
                , errors = Dict.empty
              }
            , if model.id == Nothing then
                -- The first autosave created the row: keep updating it.
                Ports.navigate { url = "/admin/posts/" ++ String.fromInt post.id ++ "/edit", replace = True }

              else
                Cmd.none
            )

        Autosaved _ _ (Err _) ->
            -- Stay dirty; the next tick retries (e.g. a slug collision).
            ( { model | saving = False }, Cmd.none )

        GotZone zone ->
            ( { model | zone = zone }, Cmd.none )

        ToggleFullscreen ->
            ( { model | fullscreen = not model.fullscreen }, Cmd.none )

        ExitFullscreen ->
            ( { model | fullscreen = False }, Cmd.none )


{-| Autosave only what the server would accept anyway. -}
valid : Fields -> Bool
valid f =
    String.trim f.title /= "" && String.trim f.slug /= ""


subscriptions : Model -> Sub Msg
subscriptions model =
    Sub.batch
        [ Time.every 30000 AutosaveTick
        , if model.fullscreen then
            Browser.Events.onKeyDown
                (D.field "key" D.string
                    |> D.andThen
                        (\k ->
                            if k == "Escape" then
                                D.succeed ExitFullscreen

                            else
                                D.fail "other key"
                        )
                )

          else
            Sub.none
        ]


inputClass : String
inputClass =
    "mt-1 block w-full border border-ink bg-paper px-3 py-2 text-[15px] text-ink focus:border-ink focus:ring-0"


fieldError : Model -> String -> Html msg
fieldError model name =
    case Dict.get name model.errors of
        Just e ->
            div [ class "mt-1 text-[13px] text-signal" ] [ text (labelFor name ++ " " ++ e) ]

        Nothing ->
            text ""


labelFor : String -> String
labelFor name =
    case name of
        "published_at" ->
            "Published date"

        _ ->
            String.toUpper (String.left 1 name) ++ String.dropLeft 1 name


textField : Model -> String -> String -> Field -> String -> Html Msg
textField model name labelText field v =
    div [ class "mb-4" ]
        [ label [ class "label" ] [ text labelText ]
        , input [ class inputClass, value v, onInput (Set field), A.name name ] []
        , fieldError model name
        ]


view : Model -> Html Msg
view model =
    let
        f =
            model.fields

        title =
            if model.id == Nothing then
                "New post"

            else
                "Edit post"
    in
    div [ class "mx-auto max-w-5xl" ]
        [ div [ class "mb-8 flex items-center justify-between gap-4" ]
            [ Html.h1 [ class "font-display text-[28px] font-bold tracking-[-0.03em] text-ink" ] [ text title ]
            , Ui.link "/admin" "← Back to posts"
            ]
        , case model.error of
            Just e ->
                div [ class "mb-6 border border-signal p-3 text-[13px] text-signal" ] [ text e ]

            Nothing ->
                text ""
        , if not model.loaded then
            div [ class "text-[13px] text-ink-3" ] [ text "Loading…" ]

          else
            Html.form [ onSubmit Save, A.id "post-form" ]
                [ textField model "title" "Title" Title f.title
                , div [ class "flex items-end gap-3" ]
                    [ div [ class "flex-1" ] [ textField model "slug" "Slug" Slug f.slug ]
                    , button [ type_ "button", onClick Slugify, class "mb-4 shrink-0 border border-ink px-3 py-2 text-[13px] hover:bg-lime hover:text-on-lime" ] [ text "From title" ]
                    ]
                , div [ class "grid gap-4 sm:grid-cols-2" ]
                    [ div [ class "mb-4" ]
                        [ label [ class "label" ] [ text "Kind" ]
                        , select [ class inputClass, onInput (Set Kind), value f.kind ]
                            (List.map (\( l, v ) -> option [ value v, A.selected (v == f.kind) ] [ text l ]) [ ( "Post", "post" ), ( "Note", "note" ), ( "Page", "page" ) ])
                        , fieldError model "kind"
                        ]
                    , div [ class "mb-4" ]
                        [ label [ class "label" ] [ text "Published date" ]
                        , input [ type_ "date", class inputClass, value f.publishedAt, onInput (Set PublishedAt) ] []
                        , fieldError model "published_at"
                        ]
                    ]
                , div [ class "grid gap-4 sm:grid-cols-2" ]
                    [ textField model "category" "Category" Category f.category
                    , textField model "tags" "Tags (comma separated)" Tags f.tags
                    ]
                , label [ class "mb-4 flex items-center gap-2 text-[14px] text-ink" ]
                    [ input [ type_ "checkbox", A.checked f.published, onCheck SetPublished ] []
                    , text "Published (visible on site)"
                    ]
                , div [ class "mb-2 flex items-center justify-end" ]
                    [ button [ type_ "button", onClick ToggleFullscreen, class "border border-ink bg-paper px-3 py-[7px] text-[12px] font-semibold tracking-[0.04em] text-ink-2 transition-colors hover:bg-lime hover:text-on-lime" ] [ text "⤢ Full screen" ] ]
                , div
                    [ A.id "editor-pane"
                    , class "editor-pane grid gap-6 lg:grid-cols-2"
                    , A.classList [ ( "is-fullscreen", model.fullscreen ) ]
                    ]
                    [ if model.fullscreen then
                        button [ type_ "button", onClick ExitFullscreen, class "absolute right-6 top-6 z-10 border border-ink bg-paper px-3 py-[7px] text-[12px] font-semibold tracking-[0.04em] text-ink-2 transition-colors hover:bg-lime hover:text-on-lime" ]
                            [ text "⤢ Exit full screen ", span [ class "text-ink-3" ] [ text "· Esc" ] ]

                      else
                        text ""
                    , div []
                        [ label [ class "label" ] [ text "Body (Markdown)" ]
                        , textarea [ class (inputClass ++ " font-mono text-[14px]"), A.rows 24, value f.body, onInput (Set Body) ] []
                        , fieldError model "body"
                        ]
                    , div []
                        [ label [ class "label" ] [ text "Preview" ]
                        , Html.node "markdown-preview"
                            [ A.attribute "html" model.previewHtml
                            , class "markdown-content !mt-1 block h-[calc(24*1.5rem+2rem)] overflow-y-auto border border-rule bg-paper-2 px-5 py-4"
                            ]
                            []
                        ]
                    ]
                , div [ class "mt-6 flex items-center gap-4" ]
                    [ Ui.primaryButton [ type_ "submit", A.disabled model.saving ] "Save"
                    , span [ class "text-[13px] text-ink-3" ] [ text (status model) ]
                    , Ui.link "/admin" "Cancel"
                    ]
                ]
        ]


status : Model -> String
status model =
    if model.dirty then
        "Unsaved changes"

    else
        case model.lastSaved of
            Just t ->
                "Autosaved " ++ pad (Time.toHour model.zone t) ++ ":" ++ pad (Time.toMinute model.zone t)

            Nothing ->
                ""


pad : Int -> String
pad n =
    String.padLeft 2 '0' (String.fromInt n)
