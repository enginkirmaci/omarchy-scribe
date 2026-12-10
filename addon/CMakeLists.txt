cmake_minimum_required(VERSION 3.16)

project(scribe-fcitx5 VERSION 0.1.2 LANGUAGES CXX)

set(REQUIRED_FCITX_VERSION 5.1.0)
find_package(Fcitx5Core ${REQUIRED_FCITX_VERSION} REQUIRED)
find_package(Fcitx5Module REQUIRED COMPONENTS DBus)

include(GNUInstallDirs)
include("${FCITX_INSTALL_CMAKECONFIG_DIR}/Fcitx5Utils/Fcitx5CompilerSettings.cmake")

add_library(scribe_commit MODULE scribe_commit.cpp)
target_link_libraries(scribe_commit PRIVATE Fcitx5::Core Fcitx5::Module::DBus)

install(TARGETS scribe_commit
    LIBRARY DESTINATION "${CMAKE_INSTALL_LIBDIR}/fcitx5")
install(FILES scribe_commit.conf
    DESTINATION "${CMAKE_INSTALL_DATADIR}/fcitx5/addon")
