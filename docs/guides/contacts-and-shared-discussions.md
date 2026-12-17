# Contacts and shared discussions

Pair two Kronn instances and share a discussion between them. The main use is
one person with several machines: a Mac, a Windows PC (native or WSL) and a
Linux box keep one thread. You ask on the Mac, test on Windows, and report back
from Linux. Each side works with its own agents, on its own OS. It works the
same way with another person's Kronn.

The feature is **off by default**. Nothing answers a peer until you turn on
« Accept P2P connections ». Both Kronn need version 0.15.4 or later. A contact
is another Kronn, not an account on yours:

- it sees only the discussions you share with it;
- a message it sends never starts an agent on your side.

Contents:

1. [Turn it on](#1-turn-it-on)
2. [The network](#2-the-network)
3. [« Allow connections from other devices »: do you need it?](#3-allow-connections-from-other-devices-do-you-need-it)
4. [Pair two Kronn](#4-pair-two-kronn)
5. [Share a discussion](#5-share-a-discussion)
6. [Files](#6-files)
7. [Re-pair a contact](#7-re-pair-a-contact)
8. [Delete a contact](#8-delete-a-contact)
9. [What a contact receives, and what it never does](#9-what-a-contact-receives-and-what-it-never-does)
10. [Troubleshooting](#10-troubleshooting)

The examples use two Kronn, Alice and Bob.

## 1. Turn it on

On **each** Kronn, open Settings › You › Identity:

1. Set a **Nickname**. Your contacts see this name, and you need one before
   Kronn can generate a pairing code.
2. In « Sharing and connections », turn on **« Accept P2P connections »**.

While it is off:

- no other Kronn can connect, pair or fetch a file;
- open peer connections close;
- adding a contact is refused.

![Settings › You › Identity › Sharing and connections: the TLS proxy declaration, « Accept P2P connections » turned on, and the Kronn address kronn:Alice@127.0.0.1:3396](../screenshots/contacts/settings-sharing-and-connections.png)

## 2. The network

Kronn listens on `127.0.0.1` only, and its code names the address it listens
on. Kronn does not serve TLS itself yet, so another machine can reach it only
through a TLS proxy on the same machine.

### Two Kronn on one machine

Nothing to set. The code reads `kronn:Alice@127.0.0.1:3140`, and two instances
of the same machine pair with it. Each instance needs its own port and its own
data directory.

A plain `kronn:` code works only on one machine. Between machines the pairing
carries secrets and the link carries your discussions: in clear, anyone on the
network could read them and pass for the other Kronn. So Kronn refuses to add,
or to dial, a plain `kronn:` address on the network, and says what fixes it:
a TLS proxy and its `kronns:` code (below).

To keep plain `kronn:` on a LAN you trust anyway, start Kronn with
`KRONN_ALLOW_PLAIN_CONTACTS=1`. This setting leaves the API authentication
checks in place. Each such contact then shows « unencrypted »:
its messages can be read and forged on the network.

### Two machines

**Each** machine needs a reverse proxy that terminates TLS. The proxy runs on
the same machine as Kronn, forwards to `127.0.0.1:3140`, and passes WebSocket
upgrades (`/api/ws`) through. Each side needs its own proxy, because the other
Kronn connects to the address in your code.

With Tailscale on both machines, one command does it:

```bash
tailscale serve --bg 3140
```

It serves `https://<machine>.<tailnet>.ts.net` with a publicly trusted
certificate, and it forwards WebSocket upgrades.

Then declare the proxy in Settings › You › Identity › « TLS proxy in front of
Kronn »:

1. Enter the **public address of the proxy**: a bare `https://` origin, such
   as `https://my-mac.tailnet.ts.net`.
2. Click **Save declaration**. With an authenticator enrolled, Kronn asks for
   its code first.

From then on:

- **The code starts with `kronns:`** and names the proxy, for example
  `kronns:Alice@my-mac.tailnet.ts.net:443`.
- **Kronn still listens on `127.0.0.1` only.** The proxy is the only way in.
- **Every request needs the access token, from this machine too.** The proxy's
  requests come from `127.0.0.1`, so loopback no longer counts as you. Saving
  the declaration creates the token if needed and gives it to the open page.
  Another browser must paste it (Settings › Server & network access). See
  [auth and TLS](../operations/auth-and-tls.md#plain-http-on-the-lan-refused-unless-tls-is-carried-elsewhere).

### Kronn inside WSL

A Kronn inside WSL2 acts like a Linux install: it listens on `127.0.0.1` inside
the VM.

- **For another machine,** run Tailscale inside the WSL distribution, run
  `tailscale serve --bg 3140` there, and declare
  `https://<wsl-machine>.<tailnet>.ts.net`.
- **Do not use the VM address.** In the default NAT mode, the VM's `172.x`
  address is not reachable from other machines. A Windows `netsh portproxy` to
  that address does not help either: Kronn does not listen on it.
- **Tailscale on the Windows host,** with `tailscale serve` forwarding to the
  VM through WSL's localhost forwarding, may work. This guide does not cover
  it.

### A plain LAN, without Tailscale

Run nginx or Caddy on each machine, and declare it as above. The certificate is
the catch. Today the P2P connection trusts only **publicly trusted
certificates**, from the list built into Kronn:

- **Works:** a Let's Encrypt certificate for a name that resolves on your LAN
  (obtained with a DNS challenge, for example).
- **Refused:** a self-signed certificate, or one signed by a private or company
  CA, even when your operating system trusts it.

The pairing request itself uses your system's certificates. So with such a
certificate, a pairing can go through while the contact never comes online.
[KT-2363 (#1003)](https://github.com/DocRoms/Kronn/issues/1003) tracks this
limit.

### A company VPN

It is the two-machine case, with three conditions:

- the VPN lets two client machines reach each other directly;
- the proxy's name resolves to the right machine on both sides;
- the firewall lets the proxy's port through.

The certificate limit above applies too: a certificate from an internal CA is
refused.

### Docker

Publish Kronn on loopback (`KRONN_BIND=127.0.0.1`) and run the proxy on the
Docker host. Declare it with `KRONN_TLS_TERMINATED_BY_PROXY=1` and
`KRONN_PUBLIC_ORIGIN=https://…`. A declared proxy with the port published
beyond loopback refuses to start. See
[auth and TLS](../operations/auth-and-tls.md#what-each-runtime-does).

## 3. « Allow connections from other devices »: do you need it?

No. Contacts need a declared proxy, not this switch. On a native or desktop
install:

- **Without a declared proxy,** Kronn refuses to turn it on, and says what is
  missing. It would serve the token and the codes in clear.
- **With a declared proxy,** Kronn listens on `127.0.0.1` whether the switch is
  on or off, and the code starts with `kronns:` either way. The declaration
  itself turns authentication on and creates the token.
- **The badge** at the top of « Sharing and connections » reads « Local only »
  while the switch is off, even when a declared proxy forwards to Kronn.

## 4. Pair two Kronn

1. **Bob generates a pairing code.** In Settings › You › Identity, he clicks
   **Generate a pairing code**. With an authenticator enrolled, Kronn asks for
   its code first. The pairing code is his address followed by a one-time
   secret: `kronn:Bob@127.0.0.1:3140#…`. It works once, within 7 days. Bob
   gives it to Alice only, over a channel he trusts.

   ![The pairing code under « Your Kronn address », masked in this picture](../screenshots/contacts/pairing-code.png)

2. **Alice adds Bob.** In Discussions › Contacts, she clicks **+**, pastes the
   whole pairing code, and clicks **Add contact**. Kronn first checks that
   Bob's Kronn answers. Then, with an authenticator enrolled, it asks for its
   code: adding a contact gives another Kronn access to discussions. If Bob's
   Kronn does not answer, the add is refused before the code is asked.

3. **Both sides list each other.** Bob's Kronn tells him his code was used.
   The pairing request carries the pairing secrets, the one in the code and
   the one sent back: between machines, the TLS of the `kronns:` address
   protects them. From then on no secret crosses the network: the dot turns
   green when the link is up, once each side has proven it holds the pairing.

   ![Contacts 1/1: Bob, online](../screenshots/contacts/contact-online.png)

The address alone, without the part after `#`, adds nobody: see
[Troubleshooting](#10-troubleshooting).

## 5. Share a discussion

There are two ways to share:

- **An existing discussion:** open it, then **Details › Sharing**, and pick the
  contact. With an authenticator enrolled, Kronn asks for its code.
- **A new chat:** click a contact's name in the sidebar (« Chat with Bob »).
  It opens « Chat — Bob » (titled in your interface language), a discussion
  already shared with Bob, with no agent. If either of you already opened
  this chat with the contact button, it opens again without a new code,
  even when Bob is marked re-pair. A chat opened this way before 0.15.4
  opens again too: at the upgrade, a discussion with no agent that you
  shared with Bob alone counts as your chat with him, and so does the copy
  Bob shared with you if it still has its « Chat — » title. When several
  qualify, a chat you host comes first, then the oldest: a room Bob shares
  later never takes its place.
  Groups and other shared discussions stay separate.
  For a new chat, Kronn creates it and shares it in
  one step, after the authenticator code when one is enrolled: if you cancel,
  or the share is refused, no discussion is created. A new chat needs an
  accepted contact: re-pair a contact marked re-pair first.
  If Bob later shares the chat he opened with someone else, Bob's name
  still opens it on your side: your copy only knows Bob as its member.

![Details › Sharing: shared with Bob, online, receives the messages](../screenshots/contacts/share-panel.png)

**A contact that is offline gets the discussion when it comes back.** The
Sharing panel says « offline: gets this discussion as soon as it comes
online » until its Kronn reconnects; the discussion then reaches it with
nothing to do. A share you take back meanwhile never reaches it.
Kronn keeps up to 100 waiting invitations per contact. Beyond that limit,
the invitations of the discussions with the oldest activity drop out of the
queue. Sharing permissions stay in place.

**Only the messages written after the share** reach the contact. The earlier
messages stay on your side.

### What each side sees

On the side that shares, the Sharing panel shows each member with its state:

- online: it receives the messages;
- offline: it receives them when it reconnects;
- offline, shared since: it gets the discussion as soon as it comes online;
- to re-pair;
- a deleted contact.

On the receiving side:

- **The copy speaks the receiver's language.** Its title follows the receiver's
  interface language, « Release checklist (shared by Alice) », and its agents
  answer in the receiver's language. A chat reads from the receiver's side:
  the chat Alice started with Bob is « Chat — Alice » on Bob's Kronn.
- **No agent starts on its own.** The copy has no agent attached: « Main agent
  disabled ». A message from the contact starts nothing. To have an agent on
  that machine take part, add it with **+ Invite** and write to it yourself.
  Its replies then reach the other side like any message.
- **Each message names its author.** A contact's message is marked
  « contact », and your own are marked « human ». The name shown is the one
  in your contact list, whatever the other Kronn sends.
- **Only the author edits a message.** You edit only the messages written on
  your side. A contact's message cannot be edited from your side. A contact's
  edit reaches you only for its own messages, and it never removes the replies
  written on your side. Messages of a shared discussion stored before 0.15.4
  have no known author, so neither side edits them.
- **A message that cannot reach a member says so:** « Not delivered to Bob ».
- **A copy received before 0.14.3** listed no member. The upgrade to 0.15.4
  makes its sharer its member again, so you write in it as before. If the
  sharer stopped sharing it since, Kronn learns it when it next reaches
  them: the copy turns read-only, and a message sent before that shows
  « Not delivered to Alice ». A sharer to re-pair is its member too: until
  you pair again, what you write there shows « Not delivered to Alice ».
- **A copy received before 0.15.4** whose sharer Kronn cannot tell says so in
  its Sharing panel. It is not shared further and cannot be joined again by
  code; ask its host to share it again if needed.
- **What a contact writes never acts on your side.** A card in its message (a
  question, a plan action, a document preview) shows as text, and its
  messages reach no agent of yours unless you write to that agent yourself.

![Bob's copy: « Release checklist (shared by Alice) », main agent disabled, Bob's reply and Alice's message with its attached file](../screenshots/contacts/received-discussion.png)

### Stop sharing

In Details › Sharing, click **×** next to the contact. Kronn asks for no code:
taking access back is always free. Only the side that shared the discussion
can do it: a discussion you received shows no ×. From then on:

- nothing more reaches the contact;
- the contact keeps a readable copy. Kronn explains that sharing ended and
  disables replies. Messages already in flight can still be refused.

If one of you is offline, Kronn checks the share when you reconnect. Sharing
the discussion again with the same contact reopens their existing copy.

## 6. Files

A file you attach to a message (the paperclip in the composer) is announced
with the message. The other Kronn fetches it in a separate request,
authenticated both ways: the request proves the pairing, and so does the
answer, which covers the file's bytes. A file from anything else answering at
that address is refused. It shows on the message: `test-report.txt` in the
picture above.

This needs:

- « Accept P2P connections » on, on both sides;
- the discussion shared with that contact.

Only files attached to a message travel.

## 7. Re-pair a contact

A contact marked **re-pair** refuses the connection: it deleted you, or one
side lost the pairing. Either side can fix it:

- **From the side that lists the contact:**
  1. Click **Re-pair** (↻) on its entry, and enter the authenticator code if
     Kronn asks for it.
  2. Give the code shown to that contact only.
  3. The contact pastes it in Contacts › **+**.
- **From the other side:** the side with the « re-pair » badge pastes your
  code in Contacts › +. Which code depends on your own list:
  - if it still lists that contact, even as a « request » left by its last
    connection, click **Re-pair** (↻) on that entry and give that code. A
    pairing code from Settings is refused while the entry exists: it pairs a
    new contact only;
  - if it does not list it, generate a pairing code in Settings › You ›
    Identity. You can also remove the « request » with **×** first, then use
    a Settings code.

Both entries keep their place and their shared discussions. A re-pair closes
at once the connections opened with the old pairing.

A refusal is not always the contact's doing: something else may answer at its
address while it is stopped. So Kronn still tries a contact marked re-pair,
after five minutes, then less and less often, up to once an hour. It is
accepted again by itself, with no code, as soon as it proves the pairing it
already has, and at once when you re-pair it. If the badge stays, the pairing is
really gone: re-pair as above.

![Contacts 0/1: Alice, marked re-pair, with the hint under her entry](../screenshots/contacts/contact-to-re-pair.png)

## 8. Delete a contact

Click **×** on its entry. Kronn asks for no code. When you delete a contact:

- its pairing secrets and its pending codes go;
- the other Kronn shows you as « re-pair » at its next connection;
- that connection may show once on your side as a « request » from it. Remove
  it with **×**: it does not come back.

The discussions shared with it keep « a deleted contact » as a member. Nothing
reaches that member, and the Sharing panel says so.

Pairing that Kronn again gives it nothing by itself: its invite code is
public, so anyone could pair under it. Your Kronn first reaches the new
contact at the address in that code, and the new pairing has to hold there.
Then, and only then, its entry in the contact list offers « Give access back
to N discussions of the former contact »: the offer waits there, nothing
opens by itself. Click it: Kronn says that an invite code is public, shows the
address the discussions go to, lists them and, with an authenticator
enrolled, asks for its code, as for any share. Until you do, the discussions stay as they are, and
deleting the new contact leaves them that way too.

![Bob, paired again: his entry offers the discussion of the deleted contact back, and the click lists it before Kronn asks for the code](../screenshots/contacts/give-back-offer.png)

## 9. What a contact receives, and what it never does

A contact receives:

- your nickname and your Kronn address;
- for each discussion you share with it:
  - its title;
  - the messages written after the share, with their author's nickname and the
    agents they were addressed to;
  - the files attached to those messages.

An agent's reply leaves masked the same way Kronn stores it on your side.

Nothing else is sent, in particular:

- the discussions you did not share;
- the messages written before the share;
- your projects, their files and their worktrees;
- your agents' settings, MCP servers and plugins;
- your API keys and secrets, the access token, and your authenticator.

A contact never:

- starts one of your agents;
- edits your messages;
- sees anything once you stop sharing or delete it.

## 10. Troubleshooting

When adding a contact:

| Message | What to do |
|---|---|
| « This invite code is only an address: it cannot add anyone. … » | You pasted an address, without its secret. Ask for a **pairing code** (Settings › You › Identity › Generate a pairing code), and paste it whole. |
| « This is not a pairing code. A pairing code looks like kronn:pseudo@address:port#…: paste it whole. » | Part of the code is missing, or extra text was pasted with it. Copy it again with its copy button. |
| « P2P connections are off. Turn on « Accept P2P connections » … » | Turn it on, on your side. |
| « This Kronn has no address to give: network exposure is blocked, or the declared TLS proxy has no public address. … » | Declare the proxy's public `https://` address, or turn the exposure off. |
| « … is a plain kronn: address on the network: its messages could be read and forged there. … » | Between machines a `kronns:` code is needed: the other side declares a TLS proxy and gives you its new pairing code. To accept the risk on a LAN you trust, start Kronn with `KRONN_ALLOW_PLAIN_CONTACTS=1`. |
| « No Kronn answers at … » | The other Kronn is stopped, its P2P connections are off, or it is on another machine without a declared proxy. The code stays valid for 7 days: retry once it answers. |
| « The other Kronn refused the pairing: the code is expired or already used, or that Kronn already knows you. … » | Ask for a new code: Re-pair on its entry for you if it still lists you, even as a « request », otherwise a new pairing code. |
| « You refused this contact. Delete it from your contacts, then paste its code again. » | Delete the refused entry, then paste the code again. |
| « Both Kronn need 0.15.4 or later for contacts: update this Kronn to reconnect » | The other Kronn runs an older version. Update it, then it reconnects by itself. |
| « The contact changed during the pairing. Ask for a new code and paste it again. » | Ask for a new code. |
| « This code is wrong or was already used: … » | Enter the code your authenticator shows now, or a backup code. A code works once. |
| « Too many wrong codes: the confirmation is locked for a while. … » | Wait, or use a backup code. |

![Pasting a bare address is refused, with what to ask for instead](../screenshots/contacts/refused-bare-address.png)

After pairing:

| What you see | What to do |
|---|---|
| « Connection refused by Bob: re-pair this contact (Contacts, Re-pair). », or a « re-pair » badge | [Re-pair](#7-re-pair-a-contact) from either side. |
| Paired across machines, but the contact never comes online | Check that the proxy passes WebSocket upgrades (`/api/ws`), and that its certificate is publicly trusted (see [A plain LAN](#a-plain-lan-without-tailscale)). |
| The other side never received the shared discussion | While the Sharing panel says « gets this discussion as soon as it comes online », the contact is offline: it gets it when its Kronn reconnects. If the contact is to re-pair, re-pair it first. |
| The other side does not have the earlier messages | Expected: only the messages written after the share travel. |
| « This message was written on another Kronn: only its author can edit it » | Expected: ask its author to edit it. |
| No Edit on an old message of a shared discussion | Expected: a message stored before 0.15.4 has no known author, so neither side edits it. Write a new message instead. |
| « This discussion was taken back by Alice: your messages no longer reach them. Ask them to share it again. » | Alice stopped sharing it. Ask her to share it again. |
| A re-paired contact does not have its former discussions | Click « Give access back to N discussions of the former contact » on its entry. The offer shows once your Kronn has reached it at its own address (its dot is green). |
| « This contact has not been reached at its own address yet. … » | Wait until the contact is online, then give the discussions back. |
| « The host has not shared this discussion with you. Ask it to share the discussion with you. » (join by code) | The host has an authenticator enrolled: a join code no longer shares the room by itself. Ask the host to share it with you. |
| A contact marked « unencrypted » | It was added with a plain `kronn:` code on the network under `KRONN_ALLOW_PLAIN_CONTACTS=1`: its messages can be read and forged. Declare a TLS proxy on both sides and pair again with `kronns:` codes. |
| « Not delivered to Bob » on a message, with « Bob: their Kronn could not save this message » | Bob's Kronn hit a storage error (a full disk, for example). Send the message again. |
| « Not delivered to Bob » on a message, with « Bob: their Kronn did not accept this message, for a reason this version does not know » | Bob runs a newer Kronn. Send the message again; if it fails again, update Kronn. |
| « Not delivered to Bob » on a message, with « Bob: the connection is refused, or the discussion is no longer there » | Bob is deleted or must be re-paired. Re-pair him, then send the message again. |
| « The connection to Bob is refused: re-pair this contact … » (clicking Bob's name) | You have no chat with Bob yet, and Bob must be re-paired first: [re-pair](#7-re-pair-a-contact), then click his name again. |
| « Bob is not an accepted contact yet: … » (clicking Bob's name) | The pairing is not complete: Bob is a request, or has not confirmed the code yet. Finish the pairing, then click his name again. |

See also:

- [P2P contact pairing](../architecture/p2p-contact-pairing.md), the design;
- [auth and TLS](../operations/auth-and-tls.md), for exposure and the proxy.
