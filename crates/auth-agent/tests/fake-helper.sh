#!/bin/sh
read -r cookie
if [ -z "$cookie" ]; then
    echo FAILURE
    exit 1
fi
echo "PAM_TEXT_INFO Place your finger on the reader"
sleep "${FAKE_HELPER_DELAY:-0}"
echo "PAM_PROMPT_ECHO_OFF Password: "
read -r answer || exit 1
if [ "$answer" = "canary-right-password" ]; then
    echo SUCCESS
else
    echo FAILURE
    exit 1
fi
