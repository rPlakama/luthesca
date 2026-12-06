Luthesca is a selfhosted Library, it's desinged for multi-account acess, to be light and a reliable reader. It contains many technologies already used by other Projects (Musika and ao3instance). (Mangas, Novels and Books)

(Initial)

A.1 Structure:
    Luthesca utilizates a Linux focused strucutred, with no version avaliable for Windows at all. This shall also be _fast_ in web-ui, by utilizing WebAssembly to render in Client, pure JS and HTML.
    About the backend, it shall utilizate SQL(sqlx) with batches of writting (env.yaml) configuration. (Default every 20s keeps the info in memory, to later actually write) -- Or in system poweroff (graceful) it writes off the information.
    Security: OpenSSL with SALT, Luthesca follows a similar security pattern of MUSIKA.
    Library Scan: Luthesca utilizates the best, why not? fd to search library, its a good tool.
    DB perfomance: Like in MUSIKA, Luthesca utilizates certain 'cheats' for SQLite (check Musika design)

B.1 Design:

 Musika follows a material you like desing, having soothing colors and rounded menus like Material you 3; (https://m3.material.io/) Having Toolbars, split buttons, progress indicators and more. Having desings both for Desktop and Mobile.

(Future) C.1: External Connections
    Luthesca is designed to be able to receive contents from other places, initially, ao3instance (where it didn't have impl yet, just keep it for the future)

