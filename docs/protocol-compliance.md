# Protocol compliance

One row per point of a protocol. "Test" names a test that proves the behaviour against the in-repo
fake servers (or the pure function), or says "open" with the reason.

| Protocol | RFC § | What mailo does | Test |
|---|---|---|---|
| IMAP + SMTP | 6409; 3501 §6.3.11; 6154 | After the submission the message is queued as an `APPEND` to the `\Sent` mailbox the server named, flagged `\Seen`, dated when it left. It rides the outbox, so offline or a refused connection retries it, and the drain makes the attempt in the same call. With no `\Sent` named it is kept locally instead of guessing a path. | `sent_copy::an_imap_send_on_a_server_that_files_nothing_uploads_a_seen_copy_to_sent_with_the_bcc`, `sent_copy::a_copy_that_could_not_be_uploaded_waits_in_the_outbox_and_is_never_sent_twice`, `sent_copy::an_imap_account_whose_server_names_no_sent_mailbox_keeps_its_copy_here` |
| IMAP + SMTP | 6409 | Gmail and Microsoft file Sent themselves, so nothing is uploaded when the submission host is under gmail.com, googlemail.com, office365.com, outlook.office.com or outlook.com (`presets::files_sent_itself`). Graph and JMAP submission are never uploaded. A wrong "no" costs a duplicate, a wrong "yes" the only copy, so anything unknown is "no". | `presets::only_servers_known_to_file_the_copy_are_taken_to` |
| Sent copy | 5322 §3.6.3 | Every kept or uploaded copy gains a folded `Bcc:` field naming the envelope recipients the headers do not (`mail_domain::mime::with_blind`). The transmitted bytes are unchanged. | `blind::*`, `submission_end_to_end::a_pop3_send_is_kept_in_sent_on_its_conversation_and_outlives_the_next_sync` (copy has Bcc, wire has none), `sent_copy::an_imap_send_...` (wire has no `bcc:` nor the address) |
| POP3 + Graph | 5322 | Graph files its copy in Sent Items, which a POP3 sync never reads, so the message is kept locally in Sent, with the Bcc, no server address. | `graph_send::a_queued_message_goes_to_graph_with_the_graph_token` |
| SMTP | 5321 §4.5.2 | Dot-stuffs the message, turns a bare LF into CRLF and adds a missing final CRLF. | `smtp::submit_plain_stuffs_a_leading_dot_and_records_extensions`, `submission_end_to_end::a_queued_message_is_submitted_whole` |
| SMTP | 5321 §4.5.3.1.6 | A line over 998 octets is refused before AUTH, permanently (retrying cannot help). | `smtp::a_line_over_998_octets_is_refused_permanently_before_anything_is_sent`, `smtp::tests::a_line_is_carried_up_to_998_octets_and_no_further` |
| SMTP | 6152, 6531 | Negotiates `8BITMIME` and `SMTPUTF8`, and downgrades the domain to its A-label. | `smtp::eight_bit_messages_require_the_extension_and_declare_it`, `smtp::each_submission_sends_the_envelope_its_server_allows` |
| SMTP | 5321 §3.3, 5322 §3.6.3 | Blind recipients are on the envelope only. | `submission_end_to_end::a_queued_message_is_submitted_whole` |
| SMTP | 5321 §4.2.1, 3463 | A 4xx reply is transient, a 5xx permanent, 421 throttled. | `smtp::refusals_distinguish_transient_from_permanent`, `smtp::a_rate_limit_backs_off_instead_of_discarding_the_message` |
| SMTP | 5321 §3.3 | One rejected `RCPT` fails the whole submission rather than sending to the accepted ones, by choice: a mail that reaches some of its recipients while the sender is told it failed is worse than a loud failure. | open (design) |
| SMTP | 6152 | A message with 8-bit octets to a server without `8BITMIME` fails (`Unsupported`); it is not downgraded to 7-bit. The composer encodes everything it writes, so only an enclosed 8-bit `message/rfc822` can reach this. | open (needs a re-encoder for enclosed messages) |
| MIME | 2046 §5.2.1, 3030 | An enclosed `message/rfc822` with a NUL or a line over 998 octets is attached as `application/octet-stream` (base64), since it cannot be carried as `binary`; every byte still arrives. | `build::enclosed_message::a_message_smtp_cannot_carry_as_itself_goes_as_a_file_never_as_binary` |
| MIME | 5322 §2.1.1, 2047, 2231, 2045 | Checked over a corpus: every octet ASCII, every line CRLF-ended and at most 78 octets, subject, names, file names and bytes read back. | `wire::every_message_is_ascii_with_lines_inside_the_limits`, `wire::what_the_user_typed_reads_back` |
| MIME | 2046 §5.1.1 | Boundaries are unique: 200 builds, no repeat, within 70 characters, appearing exactly as delimiters. | `wire::boundaries_are_never_reused_between_messages` |
| MIME | 5322 §3.3, §3.6.4 | Replies carry `In-Reply-To` and `References`; `Date` has the right weekday and `+0000`; `<uuid@sender-domain>`; a 30-id References list folds and reads back, parent last. | `wire::date_and_message_id_are_in_the_forms_rfc_5322_gives_them`, `wire::a_long_references_list_folds_and_keeps_every_id`, `build::reply_round_trips_threading_headers` |
| IMAP | 3501 §2.3.1.1, 4466 | A change of `UIDVALIDITY` drops the stored UIDs; literals are counted by length; mailbox names are modified UTF-7 and quoted. | `imap_end_to_end::a_mailbox_recreated_on_the_server_invalidates_the_uids_we_stored`, `imap_end_to_end::a_literal_body_survives_a_line_that_looks_like_a_tagged_response`, `mutf7` unit tests |
| IMAP | 9051 `UTF8=ACCEPT` | Not negotiated: names always go as modified UTF-7, which every server accepts. | open (not needed for interop) |
| JMAP | 8621 §7 | The Sent copy the server files is the transmitted bytes, so it has no Bcc: putting a `Bcc` header into the uploaded email relies on every server removing it from the transmitted message, which RFC 8621 does not make certain. | open (needs a server that can be checked) |
| POP3 | 1939, 2449 | Covered by the trace tests only. | open (best-effort scope) |

## Rules

1. A message sent from any account has exactly one copy in Sent: the server's where the pairing
   is known to file one (`SentCopy::Server`), the client's upload where the account has a Sent
   mailbox and nobody files into it (`SentCopy::Upload`), and the client's local copy where there
   is no mailbox to put it in (`SentCopy::Here`).
2. The sender's copy names its blind recipients; no byte on the wire does.
3. Nothing is written that the submission cannot carry: no line over 998 octets, no `binary`.
