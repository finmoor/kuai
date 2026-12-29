Kuai for Windows
================

Getting started
---------------
1. Use 64-bit Windows 10 or 11. Run git --version in a terminal to check
   that Git 2.31 or later is on your PATH.
2. If you used the installer, open Kuai from the Start menu. If you downloaded
   the ZIP, extract the entire archive and run Kuai\kuai.exe. Keep the kuaid
   folder next to kuai.exe, even if you move Kuai.
3. Kuai follows your system language. To choose a different language, open
   Settings > General > Language.
4. Choose Add local repository to open a local project. To start a session,
   press Ctrl+Shift+N. Press Ctrl+1 to review changes.

Before connecting to a remote host
----------------------------------
Run ssh -V to check for OpenSSH. If the command is missing, install OpenSSH
Client from Windows Optional Features. The remote host needs an SSH server
and Git 2.31 or later.

Only add hosts you trust. By default, Kuai syncs saved Remote entries,
including passwords and imported private keys. Other settings may contain
tokens. To disable Remote sync for all hosts, start Kuai, then run
kuai sync off ssh in a local terminal before adding a host. Run
kuai help sync off for the other categories.

Choose Add host from the upper-left host menu. Enter an SSH address or
a host alias from your SSH config. Verify the host key fingerprint before
connecting. Kuai installs its daemon in the remote user's ~/.kuai/ directory.

Command line
------------
Open a new terminal and run kuai --help. If the command is missing, use
%USERPROFILE%\.kuai\bin\kuai.exe in Command Prompt.

Documentation and downloads
---------------------------
https://github.com/finmoor/kuai
https://github.com/finmoor/kuai/releases/latest
