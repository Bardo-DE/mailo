//! Each step of the Add Account sheet, drawn: a title, a body and a row of buttons, from a
//! [`Step`] and nothing else. What the person does goes out as an [`Event`].

use crate::ui::style::css;
use dioxus::html::input_data::keyboard_types::NamedKey;
use dioxus::prelude::*;
use mail_core::client::provider::Provider;
use mail_domain::presets::PasswordWarning;
use mail_domain::providers::ProviderId;
use mail_logic::password::Password;
use mail_ui_kit::common::refusal;
use mail_ui_kit::provider_chip::{self, MarkAt};
use mail_ui_model::add_account::flow::{
    Choice, Event, Failure, Fault, Page, Step, Takes, Toward, Why, listed,
};
use mail_ui_model::add_account::form::{
    Edit, Field, Problem, Protocol, Security, ServerForm, Servers, Side, Wrong,
};
use mail_ui_model::copy::{controls, errors, fields, headers, status, titles};
use ui_components::base::vocab::{Availability, RowState};
use ui_components::components::content::avatar::{AvatarSize, face};
use ui_components::components::content::provider_mark::MarkProvider;
use ui_components::components::controls::button::Button;
use ui_components::components::controls::button_model::Answers;
use ui_components::components::controls::disclosure::Disclosure;
use ui_components::components::fields::field_row::{FieldRow, RowLayout};
use ui_components::components::fields::text_field_model::Invalid;
use ui_components::components::lists::list::model::ListStyle;
use ui_components::components::lists::row::size::RowSize;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::components::menus::pop_up_button::PopUpButton;
use ui_components::focus::soon::focus_soon;
use ui_components::motion::detail::stamp::EventStamp;
use ui_components::prelude::{
    FieldFocus, FieldKind, FieldText, Form, FormSection, IconSource, IconView, List, ListItem,
    Operation, PendingToken, Progress, ProgressIndicator, ProgressStyle, Row, RowLeading,
    TextField, Validity,
};
use ui_components::style::tokens::control_size::ControlSize;

/// The step's word, for its key and its `data-step`: steps that share one are the same step to
/// the person.
pub(super) fn slug(step: &Step) -> &'static str {
    match step {
        Step::Providers { .. } => "providers",
        Step::SignIn { .. } | Step::Servers { .. } => "sign-in",
        Step::Browser { page: Some(_), .. } => "browser",
        Step::Looking { .. } | Step::Adding { .. } | Step::Browser { page: None, .. } => "working",
        Step::Failed { .. } => "failed",
        Step::Closed => "none",
    }
}

/// `step`, drawn; nothing once it is closed. `again` when a failure is of an account that is
/// here, being signed in again.
pub(super) fn draw(step: &Step, choices: &[Choice], again: bool, send: Callback<Event>) -> Element {
    match step {
        Step::Providers { query, cursor } => list(choices, query, cursor.as_ref(), send),
        Step::SignIn {
            choice,
            address,
            password,
            refused,
        } => sign_in(choice, address, password.as_ref(), refused.as_deref(), send),
        Step::Servers {
            choice, form, why, ..
        } => servers(choice, form, *why, send),
        Step::Browser {
            choice,
            page: Some(page),
            ..
        } => browser(choice, page, send),
        Step::Looking { choice, .. }
        | Step::Adding { choice, .. }
        | Step::Browser {
            choice, page: None, ..
        } => rsx! {
            Frame {
                title: titles::signing_in_to(&spoken(choice)),
                mark: Some(mark(choice, MarkAt::Header)),
                send,
                body: waiting(status::THIS_TAKES_A_MOMENT.to_owned()),
                actions: rsx! {
                    Press { label: controls::CANCEL, answers: Answers::Escape, event: Pressed::Cancel, send }
                },
                // Not Cancel, which takes Return: the Return that sent the form, pressed twice,
                // must not cancel it.
                holds_keyboard: true,
            }
        },
        Step::Failed {
            choice,
            failure,
            warning,
            ..
        } => failed(choice, failure, *warning, again, send),
        Step::Closed => rsx! {},
    }
}

fn list(
    choices: &[Choice],
    query: &str,
    cursor: Option<&ProviderId>,
    send: Callback<Event>,
) -> Element {
    let items = listed(choices, query)
        .into_iter()
        .map(|choice| {
            let title = choice.listed_as();
            let id = choice.id.clone();
            let state = RowState {
                selection: cursor == Some(&choice.id),
                ..RowState::default()
            };
            let (provider, logo) = mark(choice, MarkAt::List);
            let leading = match logo {
                Some(source) => RowLeading::Source(source),
                None => RowLeading::Avatar(provider.avatar(AvatarSize::Size28)),
            };
            ListItem::row(
                choice.id.clone(),
                title.clone(),
                rsx! {
                    Row {
                        title,
                        leading,
                        size: RowSize::Settings,
                        state,
                        onclick: move |_| send.call(Event::Pick(id.clone())),
                    }
                },
            )
        })
        .collect::<Vec<_>>();
    rsx! {
        Frame {
            title: titles::ADD_ACCOUNT,
            send,
            body: rsx! {
                TextField {
                    label: fields::SEARCH_PROVIDERS,
                    value: query.to_owned(),
                    placeholder: fields::SEARCH,
                    kind: FieldKind::Search,
                    focus: FieldFocus::OnMount,
                    onsubmit: move |_| send.call(Event::Submit),
                    onkey: move |event: KeyboardEvent| {
                        let toward = match event.key() {
                            Key::Named(NamedKey::ArrowDown) => Toward::Next,
                            Key::Named(NamedKey::ArrowUp) => Toward::Previous,
                            _ => return,
                        };
                        event.prevent_default();
                        send.call(Event::Move(toward));
                    },
                    oninput: move |query| send.call(Event::Query(query)),
                }
                List {
                    label: fields::PROVIDERS,
                    items,
                    style: ListStyle::Inset,
                    cursor: cursor.cloned(),
                    onselect: move |id| send.call(Event::Cursor(id)),
                    onpick: move |id| send.call(Event::Pick(id)),
                }
            },
            actions: rsx! {
                Press { label: controls::CANCEL, event: Pressed::Cancel, send }
            },
        }
    }
}

fn sign_in(
    choice: &Choice,
    address: &str,
    password: Option<&Password>,
    refused: Option<&str>,
    send: Callback<Event>,
) -> Element {
    let ready = !address.trim().is_empty() && !password.is_some_and(Password::is_empty);
    let submit = submit_when(ready, send);
    let (label, hint) = match choice.takes {
        Takes::AppPassword => (fields::APP_PASSWORD, fields::APP_PASSWORD_HINT),
        Takes::Password | Takes::Browser => (fields::PASSWORD, fields::PASSWORD_HINT),
    };
    rsx! {
        Frame {
            title: titles::sign_in_to(&spoken(choice)),
            mark: Some(mark(choice, MarkAt::Header)),
            send,
            body: rsx! {
                TextField {
                    label: fields::EMAIL_ADDRESS,
                    value: address.to_owned(),
                    placeholder: fields::EMAIL_ADDRESS_EXAMPLE,
                    focus: FieldFocus::OnMount,
                    validity: refusal(refused),
                    oninput: move |address| send.call(Event::Address(address)),
                    onsubmit: move |_| submit.call(()),
                }
                if let Some(password) = password {
                    {secret(label, hint, password, Callback::new(move |typed| send.call(Event::Password(typed))), submit)}
                }
            },
            actions: form_actions(ready, send),
        }
    }
}

fn servers(choice: &Choice, form: &ServerForm, why: Why, send: Callback<Event>) -> Element {
    let problem = form.problem();
    let submit = submit_when(problem.is_none(), send);
    let edit = Callback::new(move |edit| send.call(Event::Server(edit)));
    let jmap = match &form.servers {
        Servers::Jmap { session, token } => Some((session, token)),
        Servers::Mail { .. } => None,
    };
    let mail = match &form.servers {
        Servers::Mail {
            incoming, outgoing, ..
        } => Some((incoming, outgoing)),
        Servers::Jmap { .. } => None,
    };
    let protocols = Protocol::ALL
        .map(|protocol| MenuItem::new(protocol, protocol_word(protocol)))
        .to_vec();
    rsx! {
        Frame {
            title: titles::sign_in_to(&spoken(choice)),
            mark: Some(mark(choice, MarkAt::Header)),
            send,
            body: rsx! {
                if why == Why::Unvouched {
                    div { class: css::add_account_caption, role: "alert", {errors::CHECK_THE_SERVERS} }
                }
                Form {
                    FormSection { title: headers::INCOMING.to_owned(),
                        FieldRow { label: fields::SERVER_TYPE, layout: RowLayout::Form,
                            PopUpButton {
                                items: protocols,
                                value: Some(form.protocol()),
                                title: Some(fields::SERVER_TYPE.to_owned()),
                                onpick: move |protocol| edit.call(Edit::Protocol(protocol)),
                            }
                        }
                        if let Some((incoming, _)) = mail {
                            {row(Field::Host(Side::Incoming), &incoming.host, fields::INCOMING_SERVER_EXAMPLE, problem, edit, submit)}
                        }
                        if let Some((session, token)) = jmap {
                            {row(Field::Session, session, fields::SESSION_ADDRESS_EXAMPLE, problem, edit, submit)}
                            FieldRow { label: fields::ACCESS_TOKEN, layout: RowLayout::Form,
                                {secret(fields::ACCESS_TOKEN, fields::ACCESS_TOKEN_HINT, token, Callback::new(move |typed| edit.call(Edit::Token(typed))), submit)}
                            }
                        }
                    }
                    if let Some((_, outgoing)) = mail {
                        FormSection { title: headers::OUTGOING.to_owned(),
                            {row(Field::Host(Side::Outgoing), &outgoing.host, fields::OUTGOING_SERVER_EXAMPLE, problem, edit, submit)}
                        }
                    }
                    FormSection { title: headers::SIGN_IN.to_owned(),
                        {row(Field::Login, &form.login, fields::USER_NAME_HINT, problem, edit, submit)}
                    }
                    if let Some((incoming, outgoing)) = mail {
                        // A port and a security have a usual answer, so they wait out of the way
                        // until one of them is wrong.
                        Advanced { forced: problem.is_some_and(|problem| matches!(problem.field, Field::Port(_))),
                            FormSection { title: headers::INCOMING.to_owned(),
                                {security(Side::Incoming, incoming.security, edit)}
                                {port(Side::Incoming, form, problem, edit, submit)}
                            }
                            FormSection { title: headers::OUTGOING.to_owned(),
                                {security(Side::Outgoing, outgoing.security, edit)}
                                {port(Side::Outgoing, form, problem, edit, submit)}
                            }
                        }
                    }
                }
            },
            actions: form_actions(problem.is_none(), send),
            // Escape works at once, and Return sends nothing: the one that sent the step before,
            // pressed twice, must not send the password to servers nobody has read.
            holds_keyboard: true,
        }
    }
}

fn browser(choice: &Choice, page: &Page, send: Callback<Event>) -> Element {
    let url = page.url.clone();
    let copy = match page.copied {
        true => controls::COPIED,
        false => controls::COPY_LINK,
    };
    rsx! {
        Frame {
            title: titles::CONTINUE_IN_BROWSER,
            mark: Some(mark(choice, MarkAt::Header)),
            send,
            body: rsx! {
                {waiting(status::finish_in_browser(&spoken(choice)))}
                div { class: css::add_account_url, "{page.url}" }
            },
            actions: rsx! {
                Button {
                    label: copy,
                    onclick: move |_| {
                        // The address is on the page to be copied by hand, and the button says
                        // Copied only once it is.
                        if mail_ui_kit::host::Host::put(&url) == mail_ui_kit::host::Copied::Yes {
                            send.call(Event::Copied);
                        }
                    },
                }
                Press { label: controls::CANCEL, event: Pressed::Cancel, send }
                Press { label: controls::OPEN_AGAIN, answers: Answers::Return, landing: true, event: Pressed::OpenAgain, send }
            },
        }
    }
}

fn failed(
    choice: &Choice,
    failure: &Failure,
    warning: Option<PasswordWarning>,
    again: bool,
    send: Callback<Event>,
) -> Element {
    let kept = matches!(failure.fault, Fault::MailRefused | Fault::SendingRefused);
    let advice = warning.map(|warning| match warning {
        PasswordWarning::Google => errors::GOOGLE_WANTS_APP_PASSWORD,
        PasswordWarning::Microsoft365 => errors::MICROSOFT_REFUSES_PASSWORDS,
    });
    let retries = failure.fault.retries();
    let no_client = failure.fault == Fault::NoClient;
    let title = match failure.fault {
        Fault::MailRefused => titles::mail_refused(&spoken(choice)),
        Fault::SendingRefused => titles::sending_refused(&spoken(choice)),
        _ if again => titles::NOT_SIGNED_IN.to_owned(),
        Fault::Keyring => titles::not_finished(&spoken(choice)),
        _ => titles::not_added(&spoken(choice)),
    };
    rsx! {
        Frame {
            title,
            send,
            body: rsx! {
                div { class: css::add_account_caption, role: "alert", {sentence(failure.fault, choice)} }
                if let Some(detail) = &failure.detail {
                    // What the sentence leaves out: the server's own words.
                    p { class: css::add_account_detail, role: "alert", "{detail}" }
                }
                if let Some(advice) = advice {
                    div { class: css::add_account_caption, role: "alert", {advice} }
                }
            },
            actions: rsx! {
                if kept {
                    // The account is kept: there is nothing to go back over or to cancel.
                    Press { label: controls::DONE, event: Pressed::Cancel, send }
                    Press { label: controls::TRY_AGAIN, answers: Answers::Return, landing: true, event: Pressed::Retry, send }
                } else {
                Press { label: controls::BACK, event: Pressed::Back, send }
                if retries {
                    Press { label: controls::CANCEL, event: Pressed::Cancel, send }
                    Press { label: controls::TRY_AGAIN, answers: Answers::Return, landing: true, event: Pressed::Retry, send }
                } else if no_client {
                    if choice.app_password {
                        Press { label: controls::USE_APP_PASSWORD, event: Pressed::UseAppPassword, send }
                    } else {
                        Press { label: controls::DONE, event: Pressed::Cancel, send }
                    }
                    Press { label: controls::LEARN_MORE, answers: Answers::Return, landing: true, event: Pressed::OpenGuide, send }
                } else {
                    Press { label: controls::DONE, answers: Answers::Return, landing: true, event: Pressed::Cancel, send }
                }
                }
            },
        }
    }
}

/// Sends the form, when a field's Return may: not before it is full.
fn submit_when(ready: bool, send: Callback<Event>) -> Callback<()> {
    Callback::new(move |()| {
        if ready {
            send.call(Event::Submit);
        }
    })
}

/// An event with nothing in it, which a button sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pressed {
    Submit,
    OpenAgain,
    Back,
    Retry,
    Cancel,
    OpenGuide,
    UseAppPassword,
}

impl From<Pressed> for Event {
    fn from(pressed: Pressed) -> Event {
        match pressed {
            Pressed::Submit => Event::Submit,
            Pressed::OpenAgain => Event::OpenAgain,
            Pressed::Back => Event::Back,
            Pressed::Retry => Event::Retry,
            Pressed::Cancel => Event::Cancel,
            Pressed::OpenGuide => Event::OpenGuide,
            Pressed::UseAppPassword => Event::UseAppPassword,
        }
    }
}

/// The column a step stands in. Escape cancels. Return is what has the keyboard's: a field sends
/// its step, a button presses itself; the step has no Return of its own.
#[component]
fn Frame(
    #[props(into)] title: String,
    #[props(default)] mark: Option<Mark>,
    send: Callback<Event>,
    body: Element,
    actions: Element,
    // The column takes the keyboard as it mounts, for a step where no field or button should.
    #[props(default)] holds_keyboard: bool,
) -> Element {
    rsx! {
        div {
            class: "{css::add_account_column} {mail_ui_kit::style::on_page}",
            tabindex: holds_keyboard.then_some("-1"),
            onmounted: move |event: MountedEvent| {
                if holds_keyboard {
                    focus_soon(event.data());
                }
            },
            onkeydown: move |event| {
                if event.key() == Key::Named(NamedKey::Escape) {
                    event.stop_propagation();
                    event.prevent_default();
                    send.call(Event::Cancel);
                }
            },
            div { class: css::add_account_header,
                if let Some((provider, logo)) = mark {
                    match logo {
                        Some(source) => rsx! {
                            span { class: css::add_account_disc, IconView { source } }
                        },
                        None => face(provider.avatar(AvatarSize::Size48)),
                    }
                }
                div { class: css::add_account_title, "{title}" }
            }
            div { class: css::add_account_body, {body} }
            div { class: css::add_account_actions, {actions} }
        }
    }
}

/// A button of a step. `landing` puts the keyboard on it as it mounts.
#[component]
fn Press(
    label: &'static str,
    #[props(default = Answers::Nothing)] answers: Answers,
    #[props(default)] landing: bool,
    #[props(default)] availability: Availability,
    event: Pressed,
    send: Callback<Event>,
) -> Element {
    rsx! {
        Button {
            label,
            answers,
            autofocus: landing,
            availability,
            onclick: move |_| send.call(event.into()),
        }
    }
}

/// A form's buttons; Continue waits until the form can be sent.
fn form_actions(ready: bool, send: Callback<Event>) -> Element {
    let availability = match ready {
        true => Availability::Enabled,
        false => Availability::Disabled,
    };
    rsx! {
        Press { label: controls::BACK, event: Pressed::Back, send }
        Press { label: controls::CANCEL, event: Pressed::Cancel, send }
        Press { label: controls::CONTINUE, answers: Answers::Return, availability, event: Pressed::Submit, send }
    }
}

/// The disclosure over what has a usual answer, open while `forced`.
#[component]
fn Advanced(forced: bool, children: Element) -> Element {
    let mut opened = use_signal(|| false);
    rsx! {
        Disclosure {
            shown: forced || opened(),
            on_toggle: move |shown| opened.set(shown),
            label: controls::ADVANCED.to_owned(),
            div { class: css::add_account_advanced, {children} }
        }
    }
}

/// A spinner and what it waits on.
fn waiting(line: String) -> Element {
    rsx! {
        div { class: css::add_account_waiting,
            Spinner {}
            span { "{line}" }
        }
    }
}

#[component]
fn Spinner() -> Element {
    let operation = use_hook(|| Operation::Running(PendingToken::start()));
    rsx! {
        ProgressIndicator {
            style: ProgressStyle::Spinner,
            progress: Progress::Unknown(operation),
            size: ControlSize::Small,
        }
    }
}

/// A secret's entry: the field keeps no copy, so one emptied by the flow is empty on screen.
fn secret(
    label: &'static str,
    placeholder: &'static str,
    held: &Password,
    typed: Callback<Password>,
    submit: Callback<()>,
) -> Element {
    rsx! {
        TextField {
            label,
            value: held.expose().to_owned(),
            placeholder,
            kind: FieldKind::Secure,
            text: FieldText::Caller,
            oninput: move |text| typed.call(Password::new(text)),
            onsubmit: move |_| submit.call(()),
        }
    }
}

/// A row of the server form that is typed into.
fn row(
    field: Field,
    value: &str,
    placeholder: impl Into<String>,
    problem: Option<Problem>,
    edit: Callback<Edit>,
    submit: Callback<()>,
) -> Element {
    let label = field_word(field);
    // What is missing holds Continue back and is not marked: the person has not got to it yet.
    let wrong = problem.filter(|problem| problem.field == field && problem.wrong == Wrong::Invalid);
    let validity = match wrong {
        Some(_) => Validity::Invalid(Invalid {
            message: errors::field_not_valid(label).into(),
            stamp: EventStamp(0),
        }),
        None => Validity::Valid,
    };
    rsx! {
        FieldRow { label, layout: RowLayout::Form,
            TextField {
                label,
                value: value.to_owned(),
                placeholder: placeholder.into(),
                validity,
                oninput: move |text| edit.call(match field {
                    Field::Host(side) => Edit::Host(side, text),
                    Field::Port(side) => Edit::Port(side, text),
                    Field::Session => Edit::Session(text),
                    Field::Login => Edit::Login(text),
                }),
                onsubmit: move |_| submit.call(()),
            }
        }
    }
}

fn port(
    side: Side,
    form: &ServerForm,
    problem: Option<Problem>,
    edit: Callback<Edit>,
    submit: Callback<()>,
) -> Element {
    match (form.port(side), form.usual_port(side)) {
        (Some(typed), Some(usual)) => row(
            Field::Port(side),
            &typed,
            usual.to_string(),
            problem,
            edit,
            submit,
        ),
        _ => rsx! {},
    }
}

fn security(side: Side, chosen: Security, edit: Callback<Edit>) -> Element {
    let label = match side {
        Side::Incoming => fields::SECURITY,
        Side::Outgoing => fields::OUTGOING_SECURITY,
    };
    let items = Security::ALL
        .map(|security| {
            let word = match security {
                Security::Tls => fields::SECURE_FROM_THE_START,
                Security::StartTls => fields::SECURE_AFTER_CONNECTING,
            };
            MenuItem::new(security, word)
        })
        .to_vec();
    rsx! {
        FieldRow { label, layout: RowLayout::Form,
            PopUpButton {
                items,
                value: Some(chosen),
                title: Some(label.to_owned()),
                onpick: move |security| edit.call(Edit::Security(side, security)),
            }
        }
    }
}

fn field_word(field: Field) -> &'static str {
    match field {
        Field::Host(Side::Incoming) => fields::INCOMING_SERVER,
        Field::Host(Side::Outgoing) => fields::OUTGOING_SERVER,
        Field::Port(Side::Incoming) => fields::PORT,
        Field::Port(Side::Outgoing) => fields::OUTGOING_PORT,
        Field::Session => fields::SESSION_ADDRESS,
        Field::Login => fields::USER_NAME,
    }
}

fn protocol_word(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Imap => fields::IMAP,
        Protocol::Pop3 => fields::POP3,
        Protocol::Jmap => fields::JMAP,
    }
}

fn sentence(fault: Fault, choice: &Choice) -> String {
    let said = match fault {
        Fault::NoClient => return errors::needs_client_id(&spoken(choice)),
        Fault::Refused => errors::SIGN_IN_REFUSED,
        Fault::Unreachable => errors::SERVER_UNREACHABLE,
        Fault::Unreadable => errors::ANSWER_UNREADABLE,
        Fault::Forbidden => errors::SIGN_IN_FORBIDDEN,
        Fault::Unsaved => errors::ACCOUNT_NOT_SAVED,
        Fault::Keyring => errors::KEYRING_NOT_REACHED,
        Fault::Elsewhere => errors::ADDRESS_ELSEWHERE,
        Fault::MailRefused => errors::MAIL_REFUSED,
        Fault::SendingRefused => errors::SENDING_REFUSED,
    };
    said.to_owned()
}

/// What `choice` is called in a sentence.
fn spoken(choice: &Choice) -> String {
    match choice.is_other() {
        true => fields::YOUR_EMAIL_SERVER.to_owned(),
        false => choice.label.clone(),
    }
}

/// The mark `choice` wears: its provider's logo, or the letter it is drawn as without one.
type Mark = (MarkProvider, Option<IconSource>);

fn mark(choice: &Choice, at: MarkAt) -> Mark {
    let provider = Provider::by_id(&choice.id);
    (
        provider_chip::mark_of(provider),
        provider_chip::logo(&provider_chip::current(), provider, at),
    )
}
