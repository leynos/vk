# Watch test fixtures

`throwaway-app-key.private.txt` and `throwaway-app-key.public.txt` are an RSA
key pair generated solely for the `vk watch` tests. The private half signs the
JSON Web Tokens that tests send to a loopback stand-in for GitHub, and the
public half lets a unit test verify that signature.

The pair is not registered with any GitHub App and authenticates nothing. Do
not replace it with a real key, and do not use it outside tests.

Regenerate the pair with:

```sh
openssl genrsa -traditional -out throwaway-app-key.private.txt 2048
openssl rsa -in throwaway-app-key.private.txt -pubout -out throwaway-app-key.public.txt
```
