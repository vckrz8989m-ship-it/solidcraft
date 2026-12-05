# Pocket CNC: phone and tablet control for GRBL machines

Design, 2026-12-05. "Pocket CNC" is a working name; the real name is Mark's to choose.

This document covers the whole system in outline and stages 1 and 2 in detail. Later stages
get their own design when their turn comes. It is a separate project from SolidCraft and
from the earlier browser tools; it is filed here only so it is kept somewhere durable.

Tags used below: **[M]** Mark decided this in conversation. **[C]** my call, open to
correction. **[?]** not known yet.

## 1. Intent

Mark runs a DIY CNC router (Flexi-HAL, grblHAL) and a plasma table built on a Creality 10 W
laser engraver frame. Today a laptop with ioSender sits at the machine. He wants to stand at
a machine with an iPhone or iPad and do the whole job from it: jog, home, set zero, run
tests, send a program, press go, and watch the cut. Later the same app should also draw the
part, make the G-code and simulate the cut, so drawing to finished part is one app.

It has to work with any GRBL-type machine, not only his two, and it should be possible to
put it in the App Store once the proof of concept works the way he wants.

## 2. Goals, non-goals, anti-goals

### Goals (whole project)

- Works on iPhone and iPad. [M]
- Works with GRBL-type controllers in general: classic Grbl 1.1, grblHAL, FluidNC. [M]
- Three machine types: router, plasma, laser. [M]
- Jog, home, zero, tests, send, go, pause, resume, stop from the phone. [M]
- Live view of the cut as it happens. [M]
- Draw, optimise, make G-code and simulate in the same app (stage 4). [M]
- A bridge box at each machine connects the controller to the network. [M]
- Can be wrapped as an App Store app later without a rewrite. [M]
- Each machine has a profile; controls a machine lacks are hidden. Z control is a switch
  in the profile, with torch height control as a later third setting. [M]

### Non-goals (for stages 1 and 2)

- Drawing, CAM, cut simulation, 3D material removal (stages 3 and 4).
- Controlling the router. It stays on the laptop and ioSender until Mark has it dialed
  in (stage 5). [M]
- Probing cycles, tool-length measurement, tool-change flows (stage 5, router).
- Torch height control.
- An editor for controller settings. The console can still send `$n=value` by hand.
- Firmware flashing.
- Access from outside the local network.
- Bluetooth, and connecting to a controller without a box.
- More than one machine on one box.
- Router CAM's "Design from words" and sketch-from-photo features. They only work inside
  claude.ai and stay in the original Router CAM. [C]

### Anti-goals (it has failed if any of these is true, even if it works)

- Motion or torch fire can start from a screen showing stale data or a dropped connection.
- A running job dies because the phone locked, slept or left Wi-Fi.
- It needs the internet to run.
- Building it changed any earlier tool (Pocket Drafter, Router CAM, GRBL Plasma CAM, the
  demos) or the router's laptop setup. [M]
- The app presents itself as an emergency stop.

## 3. Constraints

- iOS cannot open USB serial ports, so the phone can never talk to a USB-only controller
  directly. Both of Mark's controllers are USB today.
- Only one program can hold a controller's USB port at a time. Box or ioSender, never both.
- A page served over HTTPS may not open a connection to a plain local device. The app is
  therefore served by the box itself over plain HTTP on the local network.
- Over plain HTTP, Safari offers no screen wake lock and no service worker. The app keeps
  the screen awake with the silent looping video workaround. The native shell (stage 6)
  uses the real setting.
- The Flexi-HAL's processor side is powered from its USB-C port. When the box takes over
  the router it must supply that 5 V.
- USB links can drop when a VFD spindle starts (recorded in Mark's Flexi-HAL notes). The
  box sits close to the controller on a short shielded lead; Ethernet through uFlexiNET
  is the fallback for the router.
- The earlier tools are plain JavaScript with no build step. Their code is copied in,
  never edited in place. [M]
- grblHAL and Grbl are GPL-licensed. Nothing is copied from their sources. The protocol
  is implemented from the public protocol documentation, and alarm and error wording is
  our own.

### Controller behaviour the design relies on

These come from the public Grbl documentation and from memory, not from a test. Each one
is confirmed on the grblHAL simulator, and then on the real controller, before the feature
that leans on it is trusted.

- A feed hold slows to a stop but leaves the spindle, torch or laser output **on** in
  normal mode. In laser mode (`$32=1`) the firmware turns the output off during a hold
  and restores it on resume.
- An `M5` sent during a hold is not carried out until after resume. The only way to turn
  the output off in a hold is the real-time spindle-stop command, accepted only once
  motion has stopped. On resume the firmware restores the output itself, and the sender
  cannot insert a pierce delay before the moves already planned.
- A soft reset turns the output off at once and clears everything queued. A reset while
  moving loses position (alarm 3) and the machine must be homed again.
- A feed hold is ignored during homing. A feed hold during a jog cancels the jog and
  returns to Idle, not Hold.
- After an `error:` reply the controller carries on with the lines it already has.
- In normal mode a change of spindle state (`M3`, `M5`) waits for motion to finish first,
  so a plasma program already pauses for an instant at every torch on and off.
- In laser mode `M3` only powers the output while a cutting-move mode (`G1`, `G2`, `G3`)
  is active.
- Leaving check mode resets the controller, which clears temporary offsets. Check mode
  does not test travel.
- Classic Grbl 1.1 does not report whether it has been homed.
- The travel settings give the size of the bed, not where it sits in machine coordinates;
  that depends on the homing direction and is only meaningful once homed.
- On boards that reset when their USB port is opened, reconnecting restarts the
  controller.
- With hard limits on, pressing a limit switch by hand raises an alarm.

## 4. Approaches considered

**A. Web app served from the bridge box. Chosen. [M]**
The box holds the app; the phone opens it in Safari and adds it to the Home Screen.
Reuses the existing JavaScript tools almost as they are, needs no Mac, no App Store and
no yearly fee, and runs the same on iPhone, iPad and laptop. It only works on the box's
network and lives with Safari's limits.

**B. Native Swift app plus the bridge box. Not chosen.**
Best feel and App Store distribution from the start, but it needs a Mac with Xcode and a
paid developer account, and the drafting and CAM code would be rewritten in Swift or
embedded as web pages anyway.

**C. A now, wrapped in a thin native shell later. Chosen as the follow-on. [M]**
The web app from A goes inside a native wrapper for the App Store once the proof of
concept is right. Section 12 lists the rules that keep this cheap.

**D. Inside the SolidCraft fork (Rust). Parked. [M]**
Mark wants this kept for later.

Earlier decision this replaces: the Router Operator Screen design of 2026-11-26 kept
ioSender in charge and gave the iPad only Pause and Resume. Mark has agreed the box takes
over from ioSender eventually. That earlier screen is not built on or changed here.

## 5. Build order

Each stage is designed, planned and built on its own. [C]

1. **Box and control.** Connect, live status, jog, home, zero, alarms, tests, console.
2. **Run a job.** Load G-code, check it, go, pause, resume, stop. The job lives on the box.
3. **Live view.** Cut trail at kerf width for plasma and laser; 3D material removal for
   the router.
4. **Design to cut.** Pocket Drafter's drawing screen, one CAM engine with router, plasma
   and (new) laser output, simulation, send to the box.
5. **Router takeover.** Probing, tool length, tool changes, and a home for Cut Pilot.
6. **App Store wrap.**

Proving order for stages 1 and 2: the built-in simulated machine, then the grblHAL
simulator, then the plasma table with the torch's power off, then the plasma table live.
The router is not touched until stage 5.

## 6. The parts

```
 iPhone / iPad                 bridge box (one per machine)          machine
+----------------+   Wi-Fi   +-----------------------------+  USB  +------------+
|  app (Safari,  | <-------> |  box server                 | <---> | GRBL-type  |
|  Home Screen)  | HTTP + WS |   - serves the app          |       | controller |
+----------------+           |   - owns the serial port    |       +------------+
                             |   - stores and streams jobs |
                             |   - enforces safety rules   |
                             +-----------------------------+
```

Three bodies of code, all JavaScript: [C]

| Part | Runs on | Does |
|---|---|---|
| `core` | box and browser | GRBL protocol (parse status, replies, alarms), job streamer, G-code reader and checks, machine profiles, the simulated controller. No DOM, no Node-only calls. |
| `box` | the box (Node.js) | Serial port, HTTP for the app's files and uploads, one WebSocket per phone, job storage, pairing, control ownership, the jog deadman. |
| `app` | the phone's browser | Screens. Plain JavaScript modules, no framework, no build step, every library shipped with it. |

Why JavaScript on the box and not Python: the simulated controller and the G-code checks
must also run inside the app for stage 6's demo mode, and Router CAM's engine already runs
under Node. One language means that code is written once. [C]

Why the rules live on the box: the phone is the unreliable part. Whatever must hold when
the phone vanishes (stop jogging, keep the job going, refuse a second controller) is
enforced by the box, which is wired to the controller.

The app talks to the box through one small client module with its own interface. Router
CAM's machine panel expects a host object with `available`, `state`, `cmd`, `jog`, `tool`,
`pause`, `resume`, `stop`, `preRun` and `run`; an adapter that presents the client module
in that shape is written in stage 5, when the panel is copied in, by reading the panel's
code. Nothing in stages 1 and 2 has to guess that contract. [C]

Where the simulated machine runs: in stages 1 and 2 it runs on the box, behind the same
"serial port" interface as a real controller, so every rule is exercised the same way.
The streamer, the checks and the simulated controller are written in `core` without
box-only calls so that stage 6 can run them inside the app; the in-app stand-in for the
box is stage 6 work. [C]

The machine list on a box shows that box's real machine and its simulated machine. Other
boxes are plain links to their own addresses (`router.local`), each paired separately. [C]

### The box

- A Raspberry Pi running Raspberry Pi OS Lite and Node.js. A Pi Zero 2 W is the least
  that will do; a Pi 4 or 5 is fine. Exact model is left to the builder and Mark's parts
  bin. [C]
- One box per machine, named after it (`plasma.local`, `router.local`). The phone finds
  it by that name. [C]
- It joins the shop Wi-Fi. Wi-Fi details are entered when the card is written. Running as
  its own hotspot for a shop with poor Wi-Fi is a later option, not built now. [C]
- The server starts at boot, opens the controller's port once and keeps it open. If the
  link drops while idle it reconnects by itself. If it drops during a job, the job is
  marked failed and is never resumed automatically, because reconnecting can restart the
  controller.
- Connection to the controller is USB serial. The connection sits behind one small
  interface so a network address (Telnet or WebSocket, for controllers with Ethernet or
  Wi-Fi) can be added later; that is not part of stages 1 and 2. [C]

## 7. Machine profiles

A profile is a small saved record per machine. On first connection the box asks the
controller what it is (`$I`, `$$`, `$#`, `$G`) and fills in what it can; the person
corrects the rest. [C]

| Field | Values | Read from the controller? | Effect |
|---|---|---|---|
| Name | text | no | Shown everywhere. |
| Type | router, plasma, laser | laser mode setting hints at it | Picks wording, tests, checklist. |
| Z control | off, on (later: height control) | no | Off hides Z jog and Z zero, and the box refuses any program or command containing a Z word. [M] |
| Homing | off, on | yes (`$22`), can be overridden | Off hides Home. |
| Homing corner | which corner is home | yes (`$23`), can be overridden | Places the bed in machine coordinates. |
| Travel | X, Y, Z in mm | yes (`$130` to `$132`) | Bed size. Used for the outline, jog limits and bounds checks only once homed. |
| Laser mode | off, on | yes (`$32`) | Decides how test fire and Pause behave. A plasma profile with laser mode on gets a warning: GRBL Plasma CAM expects it off. |
| Full-power value | number | yes (`$30`) | What `S` value means fully on. |
| Units shown | inch, mm | no | Display only. The wire is always mm. |
| Fire on / fire off | command text | no | Defaults by type. Plasma: `M3 S1000` and `M5`, as GRBL Plasma CAM writes today. |
| Test-fire length | seconds | no | Capped at 2 s. |
| Firmware | Grbl 1.1, grblHAL, FluidNC | yes | Picks optional extras. |
| Baud rate | number | no | 115200 unless told otherwise. |

Mark's plasma table: type plasma, Z control off (the Z axis is moved by hand), homing on
(limit switches are fitted). [M] Its controller board, firmware version, baud rate, laser
mode setting and whether it restarts when its USB port is opened are [?] and are read at
the first connection, before any feature that depends on them is built for that table.

"Homed" is tracked by the box: set when a homing cycle it started finishes, and cleared
by an alarm, a reset, a reconnection or the box's own restart. Firmware that reports it
is believed instead. [C]

## 8. Stage 1: box and control

### What the person can do

- Pick a machine and see whether it is connected, with its state in plain words and one
  colour: Ready, Moving, Running, Paused, Alarm, Homing, Checking, Lost connection.
- See position from part zero, with a switch to machine position; feed and speed.
- **Jog.** Two modes, chosen on the jog pad: [C]
  - *Hold:* the axis moves while the finger is down and stops when it lifts.
  - *Step:* one tap moves one chosen distance (0.1, 1, 10, 100 mm or the inch equivalents).
  - Three speeds. A Z column appears only when the profile has Z control on.
- **Home**, when the profile has homing.
- **Unlock** after an alarm, with the alarm explained in plain English first.
- **Set zero** here, for X, Y, Z (if on) or all; **Go to zero** for X and Y.
- **Tests:**
  - *Inputs:* live view of limit switches, probe and door, to check wiring by hand.
  - *Test fire:* a short pulse. Press and hold to arm, then it fires for the profile's
    test-fire length and turns itself off.
  - *Frame* and *Check* need a loaded program and arrive with stage 2.
- **Console:** type a command, see the raw conversation. For people who know GRBL.
- **Simulated machine:** always in the machine list, no hardware needed.

### The control screen (phone, portrait)

```
+--------------------------------------+
| Plasma table              ● READY    |   state colour fills this bar
+--------------------------------------+
|  X   12.250 in    Y    4.000 in      |   tap to switch part / machine
|  Feed 0           Torch OFF          |
+--------------------------------------+
|            [  Y+  ]                  |
|     [ X- ]        [ X+ ]    (Z+)     |   Z column only when Z control is on
|            [  Y-  ]         (Z-)     |
|  Mode: Hold | Step 0.1 1 10 100      |
|  Speed: Slow | Medium | Fast         |
+--------------------------------------+
|  [Home]  [Zero X] [Zero Y] [Zero all]|
|  [Go to zero]            [Unlock]    |
+--------------------------------------+
| Control | Tests | Jobs | Console     |
+--------------------------------------+
| ██████████████  STOP  ██████████████ |   on every screen
+--------------------------------------+
```

On an iPad in landscape the readout and the jog pad sit side by side. The look (colours,
type) follows the dark style of Mark's operator-screen mockup. [C]

### How it behaves

- **Status.** The box asks the controller for status five times a second when idle and
  ten when moving, and sends each report to every connected phone. A phone that has not
  heard for more than one second greys its numbers, shows their age, and disables every
  button except Stop.
- **Hold-jog deadman.** While a finger is down the app sends a "still held" message every
  100 ms. The box feeds the controller short jog moves, topping them up while the finger
  stays down, and sends a jog cancel the moment the finger lifts, the messages stop for
  300 ms, or the phone's connection closes. A Wi-Fi drop therefore stops the machine at
  once, and if the box itself dies the machine stops at the end of a short move. Moves
  are kept inside the bed when the machine is homed.
- **Stop** depends on what the machine is doing: [C]
  - *Fire is on (plasma or laser cutting), or homing:* reset at once. The torch goes off
    immediately. Position is lost and the machine must be homed again; the app says so.
  - *Otherwise:* feed hold, wait for motion to end (Hold, or Idle after a jog), then
    reset, which keeps position. If motion has not ended within two seconds it resets
    anyway and says position may be lost. On a router the spindle keeps turning until
    the reset.
- **Test fire** is one sequence the controller times itself (fire on, dwell, fire off),
  sent in a single write so the output goes off even if the box or phone dies mid-pulse.
  The sequence depends on laser mode: with it on, a cutting-move mode has to be set first
  or nothing fires. A laser profile uses a low power the person has set. Each variant is
  proven on the simulator, then with the torch's power off or the laser at minimum,
  before it is trusted.
- **Inputs test.** With hard limits on, pressing a limit switch raises an alarm. The
  screen says this before the test and offers Unlock afterwards.
- **Alarms and errors** are shown with our own plain-English wording, the code beside it,
  and what to do next. Unknown codes show the code and the controller's own text.

## 9. Stage 2: run a job

### What the person can do

- Send a G-code file to the box from the phone (the Files picker) and see the box's list
  of stored programs. Delete one.
- Open a program and see a top view: the path, the bed outline, part zero, and where the
  head is now.
- **Frame:** the head traces the program's outer rectangle with the torch or spindle off.
- **Check:** the controller reads the whole program in its check mode without moving, and
  any refused line is listed. It does not test travel; the box's own fit check does that.
  Part zero is always set with `G10 L20`, which survives the reset that ends check mode.
- **Go:** after the box's own checks pass and the checklist is ticked, press and hold.
- While running: line count, percent, time left, the current state, Pause, Resume, Stop.

### The box's own checks before Go

A failed check blocks Go and says why. [C]

- The controller is connected, idle, not in alarm, and homed if the profile has homing.
- The program fits inside the bed from the current part zero. This runs only when the
  machine is homed; otherwise the screen says the fit was not checked.
- The program has no Z words if Z control is off.
- The program's units and distance mode are stated.
- For plasma and laser: fire-off appears after every fire-on, and no rapid move happens
  with fire on.
- This phone holds control (section 10).

### Checklist

A short tick-box list by machine type, editable in the profile. [C] Plasma starts as:
work clamp attached, air on, material clear of the path, nothing flammable near, eye
protection on. All boxes must be ticked for Go to arm.

### How it behaves

- **The box streams the job**, keeping the controller's buffer filled without overflowing
  it, using the buffer size the controller reports and falling back to one line at a time.
- **The job does not depend on the phone.** If the phone locks or drops off Wi-Fi the cut
  continues, and the phone picks up the live state when it returns. The profile has a
  switch to pause instead when the controlling phone has been gone for a set time;
  default is to continue. [C]
- **Any refused line ends the job as a Stop** (above), and the line is shown. The
  controller would otherwise carry on with the lines it already holds.
- **Pause and Resume depend on the machine type:**
  - *Router:* Pause is a feed hold; the spindle keeps turning and the screen says so.
    Resume continues.
  - *Laser (laser mode on):* Pause is a feed hold; the firmware turns the laser off and
    restores it on Resume.
  - *Plasma:* **Pause finishes the cut in progress, then waits.** [C, needs Mark's
    agreement] A torch held still burns a hole, and after a mid-cut pause the firmware
    cannot pierce again before moving. So the box never sends past the next torch-off
    while a pause is pending: the torch completes the current cut, goes off, and the
    head waits there. Resume carries on with the next pierce, clean. The screen shows
    "Pausing after this cut". To halt immediately, press Stop. This costs nothing in
    normal running, because the controller already settles at every torch on and off.
- **Stop** is as in stage 1 and ends the job.
- **If the box loses the controller mid-job** the controller finishes the few moves it
  holds and stops, possibly with the torch still on. Software cannot fix that; it is one
  reason a physical stop that cuts torch power is required.
- **Time left** comes from the program's feeds and distances. It is an estimate.

## 10. Safety rules

These are requirements, not suggestions. The box enforces each one that it can.

1. **Stop is on every screen**, always enabled, on every connected device. [M proposed
   and not objected to]
2. **Pause and Stop work from any paired device.** Everything that starts motion or fire
   needs control. [C]
3. **One device holds control at a time.** Others watch. Control is taken with a button.
   If another device holds it, that device must release it or have been disconnected for
   30 seconds; the same rule applies whether a job is idle, running or paused. So a job
   whose phone has died can be paused or stopped by any paired device at once, and
   resumed by another device after 30 seconds. [C]
4. **Devices are paired once** with a code set when the box is set up. Unpaired devices
   get nothing, not even a view. [C]
5. **Continuous motion only while a finger is held.** Step moves are bounded by the chosen
   distance. [C; refines the earlier "jog only while held"]
6. **Go and test fire need press-and-hold**, about one second, never a tap.
7. **Nothing that moves or fires is offered on stale data** (older than one second).
8. **Local network only.** The box does not reach out to the internet and is not meant to
   be exposed to it.
9. **The app says plainly that it is not an emergency stop** and that a physical one that
   cuts power is required. It never says it is safe to reach in.
10. **The first live plasma test** comes only after the same steps have passed with the
    torch's power off.

## 11. What stages 1 and 2 reuse

Very little; these stages are mostly new code. Copied in, originals untouched:

- The 2D program reader and path trace from GRBL Plasma CAM, for the top view.
- Router CAM's G-code parser as the starting point for `core`'s reader, if it lifts out
  cleanly; otherwise a fresh one. Builder's choice.
- The look of the operator-screen mockup.

The originals are Mark's claude.ai artifacts: GRBL Plasma CAM
(`0386e22d-4882-4427-b23d-fc2826c5bf47`), Router CAM
(`9c473bd1-97c8-469e-b4e1-116434f9fad7`, machine panel near the comment "machine panel:
only shows when a host program provides window.__machine"), Pocket Drafter
(`834f8e1e-1589-4ec2-a962-c465b6fc6c09`), and the Router operator screen mockup
(`43c967a4-6b18-4d2c-b8b0-c449e62ce9f1`). They are read, never republished.

The large reuse (Pocket Drafter's drawing screen, Router CAM's engine and machine panel,
Plasma CAM's kerf and lead-in logic) happens in stages 3 to 5.

## 12. Rules that keep the App Store path open

- Every file the app needs ships with it. No fonts, scripts or libraries from the
  internet.
- Nothing that exists only inside claude.ai is used.
- The app reaches the box through one client module, so a native shell can swap how the
  connection is made without touching the screens.
- The simulated machine runs in the app itself, so the app is usable, and reviewable by
  Apple, without a box or a machine.
- `core` has no browser-only and no Node-only calls.

Known risks for stage 6, recorded now: Apple can reject apps that are only a wrapped web
page, and a native shell needs a Mac, Xcode and a paid developer account. Neither affects
stages 1 to 5.

## 13. Testing

- `core` is tested on its own with the built-in test runner: status and reply parsing for
  each firmware family, the streamer against a scripted controller (including refused
  lines and a full buffer), the checks, and the profile logic.
- The simulated controller is itself tested against recorded conversations from the
  grblHAL simulator, so the two agree.
- `box` is tested end to end against the simulated controller on a pretend serial port:
  deadman timing, control hand-over, a phone vanishing mid-job, pairing.
- The app is driven in a real browser at iPhone and iPad sizes against a box running the
  simulated machine.
- Then by hand, in this order: grblHAL simulator; plasma table, torch power off; plasma
  table live.

### What "done" means for stages 1 and 2

Proven on the simulated machine, the grblHAL simulator, and Mark's plasma table with
whatever firmware it turns out to run. Classic Grbl 1.1 and grblHAL over USB are in.
FluidNC and network-attached controllers are designed for but wait until there is
hardware to prove them on. [C]

## 14. Left to the builder

- File layout, message formats, port numbers.
- The streaming method, as long as it never overflows the controller and handles a
  refused line as described.
- The Pi model and how the server is installed and kept running.
- The exact wording of alarms and errors.
- How the path top view is drawn.

## 15. Open questions

- **Where the code lives.** It cannot live in the SolidCraft repository (application code
  there is Rust only). It needs a repository of its own, which needs Mark's go-ahead.
- **The plasma table's controller:** board, firmware version, baud rate, its `$$`
  settings (laser mode `$32`, full-power value `$30`, homing `$22` and `$23`), and
  whether opening the USB port restarts it. Read at first connection, or sooner if Mark
  has a saved copy of the settings.
- **How the torch is physically fired:** which output drives it and through what. It is
  recorded in Mark's vault, which could not be reached while writing this. Together with
  the settings above it decides which test-fire and Pause variant the table uses.
- **Plasma Pause as "finish this cut, then wait"** needs Mark's agreement.
- **Shop Wi-Fi reliability** at the machines.
- **The name.**
- **Cut Pilot's home** once the box replaces the laptop at the router (stage 5).
