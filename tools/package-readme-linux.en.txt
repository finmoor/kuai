Kuai for Linux
==============

Requirements
------------
Use an x86_64 system with glibc 2.35 or later, Vulkan and X11 or Wayland.
Run git --version to check that Git 2.31 or later is on your PATH.

Installation
------------
- Ubuntu or Debian. Install the .deb with your package manager. The files
  go in /opt/kuai.
- AppImage. Make the file executable, then run it.
- Tar archive. Extract the whole .tar.gz and run ./Kuai/kuai. Keep the
  kuaid folder next to the executable. If you move the folder, launch
  Kuai from its new location to refresh the application menu shortcut.

Kuai follows your system language. To choose a different language, open
Settings > General > Language. Choose Add local repository to open a project.
Press Ctrl+Shift+N to start a session or Ctrl+1 to review changes.

Before connecting to a remote host
----------------------------------
Run ssh -V to check for an OpenSSH client. The remote host needs an SSH
server and Git 2.31 or later. A Secret Service keyring is optional. Without
one, Kuai prompts you for passwords and key passphrases when you connect.

Only add hosts you trust. By default, Kuai syncs saved Remote entries,
including passwords and imported private keys. Other settings may contain
tokens. To disable Remote sync for all hosts, start Kuai, then run
kuai sync off ssh in a local terminal before adding a host. Run
kuai help sync off for the other categories.

Choose Add host from the upper-left host menu. Enter an SSH address or an
alias from ~/.ssh/config. Verify the host key fingerprint before connecting.
Kuai installs its daemon in the remote user's ~/.kuai/ directory.

Command line
------------
Run kuai --help or ~/.kuai/bin/kuai --help. To open a repository from
the command line, run kuai followed by the repository path.

Documentation and downloads
---------------------------
https://github.com/finmoor/kuai
https://github.com/finmoor/kuai/releases/latest
