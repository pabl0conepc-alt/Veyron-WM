# The login screen (veyron-greeter)

`veyron-greeter` is a login screen for [greetd](https://sr.ht/~kennylevinsen/greetd/)
in Veyron's style. It shows the clock, the people who can log in, a password
field, the installed Wayland sessions, and buttons to suspend, restart and
power off. It runs inside `cage`, a kiosk compositor that shows one app full
screen. A greeter running inside Veyron would bring the bars, the launcher and
`super+return`, which would open a terminal before anyone has logged in.

Nothing here replaces your login manager on its own. Try the screen first,
then on a spare VT, and only then switch.

## 1. Look at it (no greetd)

```sh
veyron-greeter --demo --windowed
```

Any user and the password `demo` log in. The demo prints the session it would
start and exits.

## 2. Install

```sh
sudo pacman -S greetd cage
# Only when not installed from the package (which puts it in /usr/bin):
sudo install -Dm755 target/release/veyron-greeter /usr/local/bin/veyron-greeter
# Where it remembers the last user and session:
sudo install -d -o greeter -g greeter /var/cache/veyron-greeter
```

Settings are optional, in `/etc/veyron/greeter.conf`. The example is
`packaging/greetd/veyron-greeter.conf`: background, seed colour, dark or light,
and the first session.

## 3. Try it on a spare VT

Your current login manager stays as it is. This runs greetd once, on VT 7:

```sh
sed 's/^vt = 1/vt = 7/' packaging/greetd/config.toml > /tmp/greetd-try.toml
sudo greetd --config /tmp/greetd-try.toml
```

greetd switches to VT 7. Log in there. Check the following:

- A wrong password shows the message and empties the field.
- The session you picked starts.
- The power buttons work.

Ctrl+Alt+F1 or F2 goes back to your usual session. Ctrl+C on `greetd` ends the
try. That also ends the session started from it, so save your work there first.

## 4. Switch

```sh
sudo cp packaging/greetd/config.toml /etc/greetd/config.toml
sudo systemctl disable plasmalogin   # or sddm, gdm, lightdm: whichever is enabled
sudo systemctl enable greetd
```

The new screen comes on the next boot.

## Undo

If the screen does not come up, press Ctrl+Alt+F3, log in on the console, and
run:

```sh
sudo systemctl disable greetd
sudo systemctl enable plasmalogin    # the one you had
sudo reboot
```
