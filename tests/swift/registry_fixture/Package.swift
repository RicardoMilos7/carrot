// swift-tools-version: 6.0
import PackageDescription
let package = Package(name:"Fixture",products:[.library(name:"Fixture",targets:["Fixture"])],dependencies:[.package(path:"LocalDep")],targets:[.target(name:"Fixture",dependencies:[.product(name:"LocalDep",package:"LocalDep")])])
