//! Embedded Spotify Radio setup and controls, shared by its offer and installed package.
pub(super) const ID: &str = "spotify-radio";
#[cfg(not(windows))]
pub(super) const README: &str = "\
Keep Spotify running in the background. Spotify Radio temporarily redirects its PipeWire audio into a private capture stream and plays it through the title's radio.

With Spotify selected and the radio wheel open:

| Action | Keyboard | Xbox | PlayStation |
| --- | --- | --- | --- |
| Previous track | J | X | Square |
| Next track | L | B | Circle |
";
#[cfg(windows)]
pub(super) const README: &str = "\
Keep Spotify running in the background. Spotify Radio plays its sound through the title's radio. While it does, Windows' volume mixer shows Spotify turned down to almost nothing; your own volume comes back when the title closes. If the title was ended by force, that happens at its next start, or raise Spotify in the volume mixer yourself.\n\nNeeds Windows 10 version 2004 or later, and the Spotify app on this PC: the web player and a phone are not heard.

With Spotify selected and the radio wheel open:

| Action | Keyboard | Xbox | PlayStation |
| --- | --- | --- | --- |
| Previous track | J | X | Square |
| Next track | L | B | Circle |
";
