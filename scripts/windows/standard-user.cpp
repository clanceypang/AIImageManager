// Only used on the hosted Windows VM. Start the acceptance script as the same
// user, with the Administrators group denied, privileges removed and medium IL.
// WebView2 ignores debugging environment variables on elevated processes.
#include <windows.h>
#include <cstdio>
#include <string>

#define REQUIRE(call) if (!(call)) { std::fprintf(stderr, "Test launcher line %d failed (%lu)\n", __LINE__, GetLastError()); return 1; }

int wmain(int argc, wchar_t** argv) {
    if (argc != 3 || !GetEnvironmentVariableW(L"AIMP_CHECK_USER", nullptr, 0)) return 1;
    HANDLE self, ordinary;
    REQUIRE(OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY, &self))
    BYTE admin[SECURITY_MAX_SID_SIZE], medium[SECURITY_MAX_SID_SIZE];
    DWORD size = sizeof(admin);
    REQUIRE(CreateWellKnownSid(WinBuiltinAdministratorsSid, nullptr, admin, &size))
    SID_AND_ATTRIBUTES denied{admin, 0};
    REQUIRE(CreateRestrictedToken(self, DISABLE_MAX_PRIVILEGE | LUA_TOKEN,
        1, &denied, 0, nullptr, 0, nullptr, &ordinary))
    CloseHandle(self);
    size = sizeof(medium);
    REQUIRE(CreateWellKnownSid(WinMediumLabelSid, nullptr, medium, &size))
    TOKEN_MANDATORY_LABEL label{{medium, SE_GROUP_INTEGRITY}};
    REQUIRE(SetTokenInformation(ordinary, TokenIntegrityLevel, &label, sizeof(label) + size))

    STARTUPINFOW startup{};
    startup.cb = sizeof(startup);
    startup.dwFlags = STARTF_USESHOWWINDOW | STARTF_USESTDHANDLES;
    startup.wShowWindow = SW_HIDE;
    SECURITY_ATTRIBUTES input{sizeof(SECURITY_ATTRIBUTES), nullptr, TRUE};
    startup.hStdInput = CreateFileW(L"NUL", GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE,
        &input, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    REQUIRE(startup.hStdInput != INVALID_HANDLE_VALUE)
    startup.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
    startup.hStdError = GetStdHandle(STD_ERROR_HANDLE);
    REQUIRE(SetHandleInformation(startup.hStdOutput, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT))
    REQUIRE(SetHandleInformation(startup.hStdError, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT))
    PROCESS_INFORMATION child{};
    std::wstring cmd = L"\"";
    cmd += argv[1];
    cmd += L"\" -NoProfile -NonInteractive -File scripts\\windows\\verify.ps1 -StandardUser";
    if (std::wstring(argv[2]) == L"True") cmd += L" -Preflight";
    REQUIRE(CreateProcessAsUserW(ordinary, argv[1], cmd.data(), nullptr, nullptr,
        TRUE, 0, nullptr, nullptr, &startup, &child))
    CloseHandle(startup.hStdInput);
    CloseHandle(ordinary);
    CloseHandle(child.hThread);
    REQUIRE(WaitForSingleObject(child.hProcess, INFINITE) == WAIT_OBJECT_0)
    DWORD result;
    REQUIRE(GetExitCodeProcess(child.hProcess, &result))
    CloseHandle(child.hProcess);
    if (result) std::fprintf(stderr, "Verification process exited with code %lu\n", result);
    return static_cast<int>(result);
}
