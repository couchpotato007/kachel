#!/bin/sh
# A stand-in of polkit's helper for the headless tests. The user it is started for is appended to POLKIT_STAND_IN_LOG
# when that names a file. POLKIT_STAND_IN picks its conversation: `secret` asks for the password "right" (the default),
# `slow` waits a second before it asks and a second after the answer (so that a check can be seen), `code` asks for a code "123" that is shown, and `wait` tells of a finger and
# succeeds by itself after a second, `other` tells a wrong answer in words that are not a wrong password's. A wrong
# answer is told as an error and fails the try.
[ -n "${POLKIT_STAND_IN_LOG:-}" ] && echo "$1" >> "$POLKIT_STAND_IN_LOG"
read -r cookie
case "${POLKIT_STAND_IN:-secret}" in
  code)
    echo "PAM_PROMPT_ECHO_ON Code: "
    read -r answer
    if [ "$answer" = 123 ]; then echo SUCCESS; else echo "PAM_ERROR_MSG Sorry, try again."; echo FAILURE; fi ;;
  wait)
    echo "PAM_TEXT_INFO Place your finger on the reader"
    sleep 1
    echo SUCCESS ;;
  other)
    echo "PAM_PROMPT_ECHO_OFF Password: "
    read -r answer
    if [ "$answer" = right ]; then echo SUCCESS; else echo "PAM_ERROR_MSG Fingerprint not read, use the password."; echo FAILURE; fi ;;
  *)
    [ "${POLKIT_STAND_IN:-}" = slow ] && sleep 1
    echo "PAM_PROMPT_ECHO_OFF Password: "
    read -r answer
    [ "${POLKIT_STAND_IN:-}" = slow ] && sleep 1
    if [ "$answer" = right ]; then echo SUCCESS; else echo "PAM_ERROR_MSG Sorry, try again."; echo FAILURE; fi ;;
esac
