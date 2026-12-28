# Site add-ons

Empty in the public repository, and the images build and work without it.

`scripts/container_release.py context` puts private add-ons of one installation
here inside its release context. The Dockerfile copies them when they exist:

- `userio_hermes_dispatcher.py`: automatic triage of one owner.
- `agentcall_secretary_voice.py`: adapter to an external Secretary voice API.
  UserIO loads it only when `EXMANAGER_VOICE_URL` or its configuration file is set.
