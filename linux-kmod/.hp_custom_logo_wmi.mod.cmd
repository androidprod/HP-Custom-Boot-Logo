savedcmd_hp_custom_logo_wmi.mod := printf '%s\n'   hp_custom_logo_wmi.o | awk '!x[$$0]++ { print("./"$$0) }' > hp_custom_logo_wmi.mod
